# SPDX-License-Identifier: Apache-2.0
# Copyright (C) 2026 Heimdall contributors
"""Makes Heimdall's built-in sounds, and the vibration each one is felt as.

Each sound is a short score: notes, sweeps, noise bursts and data bursts laid out in time. The
same score gives the sound and its vibration, so what you feel follows what you hear:

- a note is a thud; a note higher or lower than the one before rises or falls;
- a sweep rises or falls (a slow rise when it lasts 150 ms or more);
- a noise or data burst, as a radio's squelch tail or its digital squawk, is a spin.

Notes closer than 40 ms are felt as one pulse, and a sound has at most four. Two sounds in a set
must not feel the same, or they could not be told apart by touch: the script stops if they do.

There are several sets, each a sound pack the apps can choose:

- soft: gentle plucks, layered tones and sweeps, for every sound.
- handheld: a consumer walkie-talkie's roger beep, squelch tail and keypad beeps.
- dispatch: a business radio's talk permit, bonk, call alert and data burst at key-up.
- digital: a digital radio's chirps and warbled squawks, as an encrypted channel sounds.
- classic: plain sine beeps, Heimdall's first sounds.

A radio set makes only the talking and channel sounds; the rest come from soft. Every sound is
made here: none is a recording or a copy of a maker's sound.

Every sound of every set is made equally loud: measured as ITU-R BS.1770 loudness (as broadcast
loudness meters do, with 100 ms blocks so the shortest beeps count), and set to the one level that
all of them reach with their peaks below -1 dBFS. The script reads each file back and stops if
any is off by more than half a decibel.

Needs numpy, scipy, soundfile and pyloudnorm (pip install numpy scipy soundfile pyloudnorm). Run from the top of the
repository; it writes each set as a folder of OGG Vorbis files in heimdall-core's sounds folder,
named for the engine's sounds, and heimdall-core's sound_styles/built_in.rs, which embeds them
with their vibrations. Its randomness is seeded, so running it again writes the same sounds:

    python tools/sounds/render_sounds.py
"""
import io
import pathlib
import sys
import zlib

import numpy as np
import pyloudnorm
import soundfile
from scipy import signal

RATE = 48_000

# Every sound, by the engine's name for it (heimdall-core's Tone::name).
TALKING = [
    "granted", "own_end", "busy", "incoming_start", "incoming_end", "cut_off", "time_warning",
    "missed", "deafened", "undeafened", "channel_changed",
]
SOCIAL = [
    "connected", "connection_lost", "contact_online", "contact_offline", "keys_changed",
    "message", "message_sent", "reply", "reaction", "nudge", "invitation", "contact_request",
    "announcement",
]
# Every sound is made this loud, or as loud as the quietest can be made without its peaks
# going over PEAK_DB: all of them the same.
TARGET_LUFS = -20.0
PEAK_DB = -1.0
# How far from the others a sound may come out, once encoded.
LOUDNESS_TOLERANCE_DB = 0.5
# Blocks this long measure loudness: short enough for a 25 ms beep, long enough to be heard as
# one sound.
LOUDNESS_BLOCK = 0.1

# How long each kind of pulse lasts when the phone plays it as a plain vibration, in ms.
PULSE_MS = {"thud": 90, "rise": 50, "fall": 50, "slowRise": 120, "spin": 60}
MERGE_MS = 40
MAX_PULSES = 4


# ── Building blocks ─────────────────────────────────────────────────────────────────────────

def seconds(n):
    return np.arange(int(round(n * RATE))) / RATE


def envelope(n, attack=0.004, release=0.03, curve=3.0):
    """An attack and an exponential fall, so nothing clicks on or off."""
    t = seconds(n)
    a = np.clip(t / max(attack, 1e-4), 0, 1)
    r = np.clip((n - t) / max(release, 1e-4), 0, 1) ** (curve / 3)
    return a * r


def tri(f, dur):
    """A soft triangle: its first odd harmonics, so it is warmer than a sine and not harsh."""
    t = seconds(dur)
    out = np.zeros_like(t)
    for k, w in ((1, 1.0), (3, 1 / 9), (5, 1 / 25), (7, 1 / 49)):
        if f * k < RATE / 2:
            out += w * ((-1) ** ((k - 1) // 2)) * np.sin(2 * np.pi * f * k * t)
    return out * envelope(dur)


def square(f, dur, harmonics=9):
    """A band-limited square, a radio beeper's sound."""
    t = seconds(dur)
    out = np.zeros_like(t)
    for k in range(1, harmonics * 2, 2):
        if f * k < RATE / 2:
            out += np.sin(2 * np.pi * f * k * t) / k
    return out * envelope(dur, 0.002, 0.01)


def sine(f, dur):
    """A plain sine, faded in and out over 5 ms so it does not click: the classic beep."""
    n = int(RATE * dur)
    i = np.arange(n)
    fade = max(1, min(RATE // 200, n // 2))
    return np.sin(2 * np.pi * f * i / RATE) * np.minimum(np.minimum(i, n - 1 - i) / fade, 1.0)


def sweep(f0, f1, dur, shape=tri):
    """A note gliding from f0 to f1, as an exponential glide."""
    t = seconds(dur)
    f = f0 * (f1 / f0) ** (t / dur)
    phase = 2 * np.pi * np.cumsum(f) / RATE
    if shape is square:
        out = sum(np.sin(k * phase) / k for k in range(1, 12, 2))
    else:
        out = np.sin(phase) + np.sin(3 * phase) / 9
    return out * envelope(dur)


def pluck(f, dur=0.35):
    """A plucked string (Karplus-Strong), soft and quick to fade."""
    n = int(dur * RATE)
    period = max(2, int(RATE / f))
    buf = RNG.uniform(-1, 1, period)
    buf = signal.lfilter([0.5, 0.5], [1], buf)
    out = np.empty(n)
    for i in range(n):
        out[i] = buf[i % period]
        buf[i % period] = 0.996 * 0.5 * (buf[i % period] + buf[(i + 1) % period])
    return out * envelope(dur, 0.001, dur * 0.8)


def noise(dur, low=300.0, high=3500.0, decay=True):
    """Band-limited noise, as a radio's squelch tail: a "kssh"."""
    n = int(dur * RATE)
    sos = signal.butter(4, [low, high], btype="band", fs=RATE, output="sos")
    out = signal.sosfilt(sos, RNG.standard_normal(n))
    out /= max(1e-9, np.max(np.abs(out)))
    env = envelope(dur, 0.002, dur * (0.9 if decay else 0.2))
    return out * env


def afsk(dur, low=1200.0, high=2200.0, baud=1200):
    """A data burst: random bits as two tones, the sound of a radio sending its ID at key-up.
    The tones are the open Bell 202 pair that amateur radio data uses, not any maker's own."""
    n = int(dur * RATE)
    bits = RNG.integers(0, 2, int(dur * baud) + 1)
    f = np.where(bits[(np.arange(n) * baud // RATE)] == 1, high, low)
    phase = 2 * np.pi * np.cumsum(f) / RATE
    return np.sin(phase) * envelope(dur, 0.003, 0.01)


def fsk4(dur, centre=1100.0, step=420.0, baud=2400):
    """A digital radio's warble: random symbols on four tones, rough and buzzy, as a squawk."""
    n = int(dur * RATE)
    symbols = RNG.integers(0, 4, int(dur * baud) + 1)
    levels = np.array([-3, -1, 1, 3]) * step / 2 + centre
    f = levels[symbols[(np.arange(n) * baud // RATE)]]
    # The symbols are smoothed a little, as a radio's filter does, and clipped a little, for grit.
    f = signal.lfilter([0.15], [1, -0.85], f)
    phase = 2 * np.pi * np.cumsum(f) / RATE
    out = np.tanh(1.8 * (np.sin(phase) + 0.3 * np.sin(2 * phase)))
    return out * envelope(dur, 0.003, 0.015)


def click(dur=0.012):
    """A detent's click, as a channel knob turning."""
    n = int(dur * RATE)
    out = RNG.standard_normal(n) * np.exp(-np.arange(n) / (0.002 * RATE))
    sos = signal.butter(2, [900, 6000], btype="band", fs=RATE, output="sos")
    return signal.sosfilt(sos, out)


def radio(x, low=350.0, high=3200.0, drive=1.6):
    """Through a small radio's speaker: band-limited and a little driven."""
    sos = signal.butter(3, [low, high], btype="band", fs=RATE, output="sos")
    return np.tanh(drive * signal.sosfilt(sos, x)) / np.tanh(drive)


def room(x, wet=0.18):
    """A small room's reverb (Schroeder's combs and all-passes), for the soft sounds."""
    out = np.concatenate([x, np.zeros(int(0.25 * RATE))])
    wet_sig = np.zeros_like(out)
    for ms, g in ((29.7, 0.77), (37.1, 0.74), (41.1, 0.72), (43.7, 0.70)):
        d = int(ms * RATE / 1000)
        a = np.zeros(d + 1)
        a[0], a[d] = 1, -g
        wet_sig += signal.lfilter([1], a, out)
    for ms, g in ((5.0, 0.7), (1.7, 0.7)):
        d = int(ms * RATE / 1000)
        b = np.zeros(d + 1)
        b[0], b[d] = -g, 1
        a = np.zeros(d + 1)
        a[0], a[d] = 1, -g
        wet_sig = signal.lfilter(b, a, wet_sig)
    return out + wet * wet_sig / 4


def note(name):
    """A note's frequency, such as "A4" or "C#5"."""
    names = {"C": -9, "D": -7, "E": -5, "F": -4, "G": -2, "A": 0, "B": 2}
    semis = names[name[0]] + name.count("#") - name.count("b")
    return 440.0 * 2 ** ((semis + 12 * (int(name[-1]) - 4)) / 12)


# ── Scores ──────────────────────────────────────────────────────────────────────────────────

class Score:
    """A sound as parts laid out in time, and the vibration those parts make."""

    def __init__(self, name, post=None):
        global RNG
        # Each sound's own randomness, so changing one leaves the others as they were.
        RNG = np.random.default_rng(zlib.crc32(name.encode()))
        self.parts = []
        self.feel = []
        self.pitch = None
        self.post = post

    def _step(self, at, pitch):
        kind = "thud"
        if self.pitch is not None and pitch > self.pitch * 1.02:
            kind = "rise"
        elif self.pitch is not None and pitch < self.pitch / 1.02:
            kind = "fall"
        self.pitch = pitch
        self.feel.append((at, kind))

    def add(self, at, sig, gain=1.0):
        self.parts.append((at, sig * gain))
        return self

    def tone(self, at, f, dur, gain=1.0, shape=tri):
        self._step(at, f)
        return self.add(at, shape(f, dur), gain)

    def pluck(self, at, f, dur=0.35, gain=1.0):
        self._step(at, f)
        return self.add(at, pluck(f, dur), gain)

    def glide(self, at, f0, f1, dur, gain=1.0, shape=tri):
        self.feel.append((at, "fall" if f1 < f0 else ("slowRise" if dur >= 0.15 else "rise")))
        self.pitch = f1
        return self.add(at, sweep(f0, f1, dur, shape), gain)

    def burst(self, at, sig, gain=1.0):
        """A noise or data burst, felt as a spin."""
        self.feel.append((at, "spin"))
        return self.add(at, sig, gain)

    def click(self, at, gain=1.0):
        """A detent's click: heard, and too slight to feel on its own."""
        return self.add(at, click(), gain)

    def length(self):
        """Seconds from its start to the end of its last part, before any reverb."""
        return max(at + len(s) / RATE for at, s in self.parts)

    def audio(self):
        n = max(int(round(at * RATE)) + len(s) for at, s in self.parts)
        out = np.zeros(n)
        for at, s in self.parts:
            i = int(round(at * RATE))
            out[i:i + len(s)] += s
        return self.post(out) if self.post else out

    def pulses(self):
        """The vibration: (at ms, kind) per pulse, notes closer than 40 ms as one, at most four."""
        merged = []
        for at, kind in sorted(self.feel):
            ms = int(round(at * 1000))
            if merged and ms - merged[-1][0] < MERGE_MS:
                continue
            merged.append((ms, kind))
        return merged[:MAX_PULSES]


def strum(*names, dur=0.35):
    """Plucks a few ms apart, heard as one strum."""
    n = max(int(dur * RATE) + int(0.012 * RATE) * len(names), 1)
    out = np.zeros(n)
    for i, name in enumerate(names):
        p = pluck(note(name), dur)
        at = int(0.012 * RATE) * i
        out[at:at + len(p)] += p
    return out / len(names) ** 0.5


# Each sound's vibration is planned as its shape (T thud, R rise, F fall, S slow rise, P spin,
# _ a pause), so that none in a set feels like another; the comment after each says its shape.

def soft():
    """Gentle sounds: plucks, layered tones and sweeps in a small room."""
    S = lambda name: Score(name, post=room)
    out = {}
    # Social sounds, shared by every set.
    out["message"] = S("message").glide(0, note("A5"), note("E6"), 0.08, 0.7)  # R
    out["message_sent"] = S("message_sent").glide(0, note("E6"), note("A5"), 0.08, 0.6)  # F
    out["reply"] = S("reply").glide(0, note("A5"), note("E6"), 0.08, 0.7).glide(0.22, note("C6"), note("A6"), 0.08, 0.6)  # R _ R
    out["reaction"] = S("reaction").glide(0, note("C6"), note("G6"), 0.2, 0.4).add(0.02, strum("C6", "E6", "G6"), 0.5)  # S
    out["contact_online"] = S("contact_online").pluck(0, note("D5")).pluck(0.26, note("A5"))  # T _ R
    out["contact_offline"] = S("contact_offline").pluck(0, note("A5")).pluck(0.26, note("D5"))  # T _ F
    out["connected"] = S("connected").tone(0, note("C5"), 0.08).tone(0.08, note("G5"), 0.08).glide(0.16, note("G5"), note("C6"), 0.2)  # T R S
    out["connection_lost"] = S("connection_lost").tone(0, note("G4"), 0.08).tone(0.08, note("E4"), 0.08).tone(0.16, note("C4"), 0.08).glide(0.24, note("C4"), note("G3"), 0.2)  # T F F F
    out["keys_changed"] = S("keys_changed").tone(0, note("E4"), 0.1).tone(0.12, note("E4"), 0.1).tone(0.4, note("C4"), 0.25)  # T T _ F
    out["nudge"] = S("nudge").tone(0, note("G4"), 0.07).tone(0.25, note("G4"), 0.07).tone(0.5, note("G4"), 0.07)  # T _ T _ T
    out["invitation"] = S("invitation").pluck(0, note("E5")).pluck(0.1, note("G5")).pluck(0.2, note("C6")).glide(0.3, note("C6"), note("G6"), 0.2)  # T R R S
    out["contact_request"] = S("contact_request").burst(0, strum("D5", "F#5", "A5"), 0.8).glide(0.12, note("A5"), note("D6"), 0.1)  # P R
    out["announcement"] = S("announcement").tone(0, note("C5"), 0.1).tone(0.1, note("E5"), 0.1).tone(0.2, note("G5"), 0.1).tone(0.3, note("G5"), 0.3)  # T R R T
    # Talking.
    out["granted"] = S("granted").tone(0, note("C5"), 0.09).tone(0.07, note("G5"), 0.14)  # T R
    out["own_end"] = S("own_end").tone(0, note("G5"), 0.07).tone(0.07, note("C5"), 0.12, 0.8)  # T F
    out["busy"] = S("busy").tone(0, note("D4"), 0.12).tone(0.26, note("D4"), 0.14)  # T _ T
    out["incoming_start"] = S("incoming_start").burst(0, strum("E5", "B5"), 0.8)  # P
    out["incoming_end"] = S("incoming_end").burst(0, strum("B5", "E5"), 0.7).glide(0.08, note("E5"), note("B4"), 0.1, 0.5)  # P F
    out["cut_off"] = S("cut_off").tone(0, note("G4"), 0.1).tone(0.1, note("D4"), 0.1).tone(0.2, note("G3"), 0.2)  # T F F
    out["time_warning"] = S("time_warning").pluck(0, note("A5")).pluck(0.1, note("A5")).pluck(0.2, note("A5"))  # T T T
    out["missed"] = S("missed").pluck(0, note("E5")).pluck(0.1, note("C5")).pluck(0.2, note("G5"))  # T F R
    out["deafened"] = S("deafened").glide(0, note("E5"), note("C5"), 0.08).glide(0.1, note("C5"), note("A4"), 0.1)  # F F
    out["undeafened"] = S("undeafened").glide(0, note("A4"), note("C5"), 0.08).glide(0.1, note("C5"), note("E5"), 0.1)  # R R
    out["channel_changed"] = S("channel_changed").click(0, 0.3).pluck(0.01, note("G5"), 0.2, 0.6)  # T
    return out


def handheld():
    """A consumer walkie-talkie: beeper tones, a roger beep, a squelch tail."""
    R = lambda name: Score(name, post=radio)
    out = {}
    out["granted"] = R("granted").glide(0, 1300, 1700, 0.05, 0.8, square).tone(0.07, 1700, 0.05, 0.8, square)  # R T
    # The roger beep: a quick falling three-note melody as you let go.
    out["own_end"] = R("own_end").tone(0, 1600, 0.045, 0.7, square).tone(0.06, 1300, 0.045, 0.7, square).tone(0.12, 1000, 0.06, 0.7, square)  # T F F
    out["busy"] = R("busy").tone(0, 480, 0.14, 0.8, square).tone(0.26, 480, 0.14, 0.8, square)  # T _ T
    # Squelch opening, then the other side's carrier; and the "kssh" of its tail as it drops.
    out["incoming_start"] = R("incoming_start").burst(0, noise(0.05, decay=False), 0.4).tone(0.06, 1200, 0.04, 0.4, square)  # P T
    out["incoming_end"] = R("incoming_end").burst(0, noise(0.16), 0.6)  # P
    out["cut_off"] = R("cut_off").tone(0, 1000, 0.08, 0.8, square).tone(0.1, 700, 0.08, 0.8, square).burst(0.32, noise(0.2), 0.6)  # T F _ P
    out["time_warning"] = R("time_warning").tone(0, 2000, 0.04, 0.7, square).tone(0.09, 2000, 0.04, 0.7, square).tone(0.18, 2000, 0.04, 0.7, square)  # T T T
    # A call melody, as a walkie-talkie's call button plays.
    out["missed"] = R("missed").tone(0, 1047, 0.08, 0.7, square).tone(0.1, 1319, 0.08, 0.7, square).tone(0.2, 1047, 0.08, 0.7, square).tone(0.3, 1568, 0.12, 0.7, square)  # T R F R
    out["deafened"] = R("deafened").tone(0, 1200, 0.06, 0.7, square).tone(0.08, 800, 0.08, 0.7, square)  # T F
    out["undeafened"] = R("undeafened").tone(0, 800, 0.06, 0.7, square).tone(0.08, 1200, 0.08, 0.7, square)  # T R
    # The keypad's beep as the channel changes.
    out["channel_changed"] = R("channel_changed").click(0, 0.6).tone(0.008, 2400, 0.03, 0.5, square)  # T
    return out


def dispatch():
    """A business radio: talk permit, bonk, call alert, and a data burst at key-up."""
    R = lambda name: Score(name, post=lambda x: radio(x, 300, 3400, 1.3))
    out = {}
    # The talk permit: "dah-dit", then up. Its own pitch and rhythm: never a maker's chirp (steady
    # pulses at 911 or 1800 Hz).
    out["granted"] = R("granted").tone(0, 1400, 0.06, 0.8, square).tone(0.085, 1400, 0.03, 0.8, square).glide(0.14, 1400, 2100, 0.05, 0.8, square)  # T T R
    out["own_end"] = R("own_end").tone(0, 1500, 0.05, 0.7, square).tone(0.06, 1100, 0.06, 0.7, square)  # T F
    # The bonk: low, its pitch dropping, twice.
    out["busy"] = R("busy").glide(0, 330, 250, 0.12, 0.9, square).glide(0.22, 330, 250, 0.12, 0.9, square)  # F _ F
    # The other side's ID going by as a data burst at key-up; at the end, a tick and a short tail.
    out["incoming_start"] = R("incoming_start").burst(0, afsk(0.17), 0.35)  # P
    out["incoming_end"] = R("incoming_end").tone(0, 1100, 0.04, 0.4, square).burst(0.05, noise(0.09), 0.45)  # T P
    # Refused: "bah - bah", then it falls away.
    out["cut_off"] = R("cut_off").tone(0, 400, 0.09, 0.9, square).tone(0.25, 400, 0.09, 0.9, square).glide(0.5, 400, 250, 0.16, 0.9, square)  # T _ T _ F
    out["time_warning"] = R("time_warning").tone(0, 1400, 0.05, 0.7, square).tone(0.07, 1900, 0.05, 0.7, square).tone(0.14, 1400, 0.05, 0.7, square)  # T R F
    # A call alert: four medium tones.
    out["missed"] = R("missed").tone(0, 950, 0.07, 0.8, square).tone(0.12, 950, 0.07, 0.8, square).tone(0.24, 950, 0.07, 0.8, square).tone(0.36, 950, 0.07, 0.8, square)  # T T T T
    out["deafened"] = R("deafened").tone(0, 1200, 0.05, 0.7, square).tone(0.07, 900, 0.05, 0.7, square).tone(0.14, 700, 0.07, 0.7, square)  # T F F
    out["undeafened"] = R("undeafened").tone(0, 700, 0.05, 0.7, square).tone(0.07, 900, 0.05, 0.7, square).tone(0.14, 1200, 0.07, 0.7, square)  # T R R
    # The channel knob: a detent's click and a short tick.
    out["channel_changed"] = R("channel_changed").click(0, 0.8).tone(0.01, 1600, 0.025, 0.4, square)  # T
    return out


def digital():
    """A digital radio: chirps, and the warbled squawk an encrypted channel makes."""
    R = lambda name: Score(name, post=lambda x: radio(x, 300, 3400, 2.0))
    out = {}
    # A short rising chirp, twice.
    out["granted"] = R("granted").glide(0, 1000, 2400, 0.05, 0.7, square).glide(0.08, 1000, 2400, 0.05, 0.7, square)  # R R
    out["own_end"] = R("own_end").burst(0, fsk4(0.05), 0.4).glide(0.06, 2000, 1100, 0.05, 0.6, square)  # P F
    out["busy"] = R("busy").tone(0, 260, 0.08, 0.9, square).tone(0.11, 260, 0.08, 0.9, square).tone(0.22, 260, 0.08, 0.9, square)  # T T T
    # The squawk at key-up: a burst of garbled symbols, then the voice.
    out["incoming_start"] = R("incoming_start").burst(0, fsk4(0.16), 0.4)  # P
    out["incoming_end"] = R("incoming_end").burst(0, fsk4(0.06), 0.35).tone(0.08, 900, 0.035, 0.35, square)  # P T
    # Cut off: the squawk breaking up, and falling away.
    out["cut_off"] = R("cut_off").burst(0, fsk4(0.08), 0.5).burst(0.1, fsk4(0.08, centre=800), 0.5).glide(0.2, 900, 300, 0.18, 0.8, square)  # P P F
    out["time_warning"] = R("time_warning").glide(0, 2400, 1600, 0.04, 0.7, square).glide(0.08, 2400, 1600, 0.04, 0.7, square).glide(0.16, 2400, 1600, 0.04, 0.7, square)  # F F F
    out["missed"] = R("missed").glide(0, 1000, 2000, 0.06, 0.7, square).tone(0.1, 2000, 0.06, 0.7, square).glide(0.2, 2000, 1000, 0.06, 0.7, square)  # R T F
    out["deafened"] = R("deafened").burst(0, fsk4(0.05), 0.4).glide(0.25, 1800, 600, 0.12, 0.6, square)  # P _ F
    out["undeafened"] = R("undeafened").burst(0, fsk4(0.05), 0.4).glide(0.25, 600, 1800, 0.12, 0.6, square)  # P _ R
    out["channel_changed"] = R("channel_changed").click(0, 0.7).tone(0.008, 2200, 0.03, 0.4, square)  # T
    return out


# The classic beeps: (Hz, ms) one after another, 0 Hz for a gap.
CLASSIC = {
    "incoming_start": [(880.0, 50), (1320.0, 70)],
    "incoming_end": [(1320.0, 50), (880.0, 70)],
    "granted": [(1046.5, 90)],
    "own_end": [(784.0, 60)],
    "busy": [(420.0, 140), (0, 80), (420.0, 140)],
    # A rising chord, and the same falling further.
    "connected": [(523.3, 60), (659.3, 60), (784.0, 100)],
    "connection_lost": [(784.0, 60), (659.3, 60), (523.3, 60), (392.0, 140)],
    # Two short notes apart, so they do not sound like someone talking.
    "contact_online": [(740.0, 40), (0, 30), (987.8, 60)],
    "contact_offline": [(987.8, 40), (0, 30), (740.0, 60)],
    "cut_off": [(784.0, 70), (0, 30), (523.3, 70), (0, 30), (392.0, 120)],
    "time_warning": [(1568.0, 40), (0, 50), (1568.0, 40), (0, 50), (1568.0, 40)],
    "invitation": [(1318.5, 60), (0, 30), (1568.0, 60), (0, 30), (2093.0, 90)],
    "keys_changed": [(330.0, 120), (0, 40), (330.0, 120), (0, 40), (262.0, 200)],
    # Two quick high notes: short, so it rides over talk.
    "message": [(1760.0, 35), (0, 25), (2093.0, 45)],
    "message_sent": [(1568.0, 30)],
    # The message notes, and one higher: it is to you.
    "reply": [(1760.0, 35), (0, 25), (2093.0, 35), (0, 25), (2637.0, 50)],
    # A quick upward blip.
    "reaction": [(1318.5, 30), (1975.5, 45)],
    # Down for quiet, up for sound again.
    "deafened": [(659.3, 60), (0, 20), (440.0, 100)],
    "undeafened": [(440.0, 60), (0, 20), (659.3, 100)],
    # A short high tick, as a channel knob.
    "channel_changed": [(2093.0, 25)],
    # The invitation's notes, coming back down.
    "contact_request": [(1318.5, 60), (0, 30), (1568.0, 60), (0, 30), (1318.5, 90)],
    # A knock, knock.
    "nudge": [(392.0, 50), (0, 70), (392.0, 50), (0, 140), (587.3, 90)],
    "missed": [(659.3, 70), (0, 40), (523.3, 70), (0, 40), (659.3, 110)],
    # A fanfare, lower than the invitation.
    "announcement": [(523.3, 80), (0, 20), (659.3, 80), (0, 20), (784.0, 80), (0, 20), (1046.5, 160)],
}


def classic():
    """Heimdall's first sounds: plain beeps, each note felt as a thud, rise or fall."""
    out = {}
    for name, notes in CLASSIC.items():
        score = Score(name)
        at = 0.0
        for hz, ms in notes:
            if hz:
                score.tone(at, hz, ms / 1000, shape=sine)
            at += ms / 1000
        out[name] = score
    return out


SETS = {"soft": soft, "handheld": handheld, "dispatch": dispatch, "digital": digital,
        "classic": classic}
# Sets whose sounds came before vibrations followed sounds: two may feel alike.
FEEL_ALIKE_ALLOWED = {"classic"}


# ── Levels and checks ───────────────────────────────────────────────────────────────────────

def loudness(x):
    """ITU-R BS.1770 loudness in LUFS, in 100 ms blocks; a sound shorter than one is measured
    with silence after it, as it is heard."""
    n = int(LOUDNESS_BLOCK * RATE)
    if len(x) < n:
        x = np.concatenate([x, np.zeros(n - len(x))])
    return pyloudnorm.Meter(RATE, block_size=LOUDNESS_BLOCK).integrated_loudness(x)


def peak_db(x):
    return 20 * np.log10(np.max(np.abs(x)))


def loudest(x):
    """How loud a sound can be made before its peak reaches PEAK_DB."""
    return loudness(x) + PEAK_DB - peak_db(x)


def level(x, target):
    """The sound made `target` LUFS loud."""
    return x * 10 ** ((target - loudness(x)) / 20)


# A pause between pulses this long or longer is felt as one, and tells two shapes apart.
PAUSE_MS = 150


def shape(pulses):
    """How a vibration feels: its kinds of pulse in order, and where it pauses."""
    out = []
    for i, (ms, kind) in enumerate(pulses):
        if i and ms - pulses[i - 1][0] - PULSE_MS[pulses[i - 1][1]] >= PAUSE_MS:
            out.append("pause")
        out.append(kind)
    return tuple(out)


def check_unlike(heard):
    """No two sounds heard together may feel the same: strength alone is too fine to tell two
    apart, under a screen reader's own taps above all, so each needs its own shape."""
    by_shape = {}
    for name, score in heard.items():
        by_shape.setdefault(shape(score.pulses()), []).append(name)
    return [names for names in by_shape.values() if len(names) > 1]


# Where it writes, from the top of the repository.
SOUNDS_DIR = pathlib.Path("crates/heimdall-core/sounds")
TABLE = pathlib.Path("crates/heimdall-core/src/sound_styles/built_in.rs")
# The longest a sound may be: the engine holds a few seconds of sound at most.
MAX_SECONDS = 1.5
# "You can talk" plays as you start: no longer than this, or it talks over you.
MAX_GRANTED_SECONDS = 0.25
# A tail quieter than this is cut off.
TAIL_DB = -50


def trimmed(x):
    loud = np.nonzero(np.abs(x) > 10 ** (TAIL_DB / 20))[0]
    end = loud[-1] + int(0.005 * RATE) if len(loud) else 0
    x = x[:end].copy()
    fade = min(len(x), int(0.005 * RATE))
    if fade:
        x[-fade:] *= np.linspace(1, 0, fade)
    return x


def ogg_crc(data):
    """An Ogg page's checksum: CRC-32 with polynomial 0x04c11db7, unreflected, from zero."""
    crc = 0
    for b in data:
        crc ^= b << 24
        for _ in range(8):
            crc = ((crc << 1) ^ 0x04C11DB7 if crc & 0x80000000 else crc << 1) & 0xFFFFFFFF
    return crc


def same_serial(data, serial):
    """The encoder numbers each Ogg stream at random; this numbers it the same every time, so
    the files come out the same each run."""
    out = bytearray(data)
    i = 0
    while i < len(out):
        assert out[i:i + 4] == b"OggS", "not an Ogg page"
        segments = out[i + 26]
        length = 27 + segments + sum(out[i + 27:i + 27 + segments])
        out[i + 14:i + 18] = serial.to_bytes(4, "little")
        out[i + 22:i + 26] = bytes(4)
        out[i + 22:i + 26] = ogg_crc(out[i:i + length]).to_bytes(4, "little")
        i += length
    return bytes(out)


def write_ogg(path, audio, name):
    buf = io.BytesIO()
    soundfile.write(buf, audio.astype(np.float32), RATE, format="OGG", subtype="VORBIS")
    path.write_bytes(same_serial(buf.getvalue(), zlib.crc32(name.encode())))


def camel(name):
    return "".join(w.capitalize() for w in name.split("_"))


KIND = {"thud": "Thud", "rise": "Rise", "fall": "Fall", "slowRise": "SlowRise", "spin": "Spin"}


def rust_table(made, feel):
    """The Rust that embeds the sounds, and their vibrations."""
    lines = [
        "// Made by tools/sounds/render_sounds.py: change that and run it again, not this.",
        "",
        "use super::{Feel, Pulse, SoundStyle};",
        "use crate::audio::Tone;",
        "",
        "/// A style's own file for a sound, as OGG Vorbis.",
        "#[rustfmt::skip]",
        "pub(super) fn file(style: SoundStyle, tone: Tone) -> Option<&'static [u8]> {",
        "    Some(match (style, tone) {",
    ]
    for set_name, names in made.items():
        for name in names:
            lines.append(f"        (SoundStyle::{camel(set_name)}, Tone::{camel(name)}) => "
                         f'include_bytes!("../../sounds/{set_name}/{name}.ogg"),')
    lines += ["        _ => return None,", "    })", "}", "",
              "/// How a sound of a style is felt.",
              "#[rustfmt::skip]",
              "pub(super) fn feel(style: SoundStyle, tone: Tone) -> &'static [Pulse] {",
              "    match (style, tone) {"]
    for set_name, sounds in feel.items():
        for name, pulses in sounds.items():
            body = ", ".join(f"Pulse {{ at_ms: {ms}, feel: Feel::{KIND[k]} }}" for ms, k in pulses)
            lines.append(f"        (SoundStyle::{camel(set_name)}, Tone::{camel(name)}) => &[{body}],")
    lines += ["        _ => &[],", "    }", "}", ""]
    return "\n".join(lines)


def main():
    if len(sys.argv) != 1:
        sys.exit(__doc__)
    base = soft()
    problems = []
    feel = {}
    made = {}
    for set_name, make in SETS.items():
        own = base if set_name == "soft" else make()
        # What is heard with this set chosen: its own sounds, and soft's for the rest.
        heard = {**base, **own}
        missing = [n for n in TALKING + SOCIAL if n not in heard]
        if missing:
            problems.append(f"{set_name} has no sound for {', '.join(missing)}")
        for names in [] if set_name in FEEL_ALIKE_ALLOWED else check_unlike(heard):
            problems.append(f"in {set_name}, {' and '.join(names)} would feel the same: {' '.join(shape(heard[names[0]].pulses()))}")
        made[set_name] = own
        feel[set_name] = {name: heard[name].pulses() for name in sorted(own)}
    # Every sound of every set as one loudness: the target, or what the quietest can reach.
    raw = {(set_name, name): trimmed(score.audio() - np.mean(score.audio()))
           for set_name, own in made.items() for name, score in own.items()}
    target = min(TARGET_LUFS, min(loudest(x) for x in raw.values()))
    heard_at = {}
    for set_name, own in made.items():
        folder = SOUNDS_DIR / set_name
        folder.mkdir(parents=True, exist_ok=True)
        for old in folder.glob("*.ogg"):
            old.unlink()
        for name, score in own.items():
            audio = level(raw[(set_name, name)], target)
            if len(audio) > MAX_SECONDS * RATE:
                problems.append(f"{set_name}/{name} is longer than {MAX_SECONDS} seconds")
            if name == "granted" and score.length() > MAX_GRANTED_SECONDS:
                problems.append(f"{set_name}/granted is longer than {MAX_GRANTED_SECONDS} seconds")
            path = folder / f"{name}.ogg"
            # Encoding changes a short sound's loudness a little, and not in step with its
            # gain: measured as the apps will hear it, decoded from the file, and if it is off,
            # the gain within a decibel that comes out nearest is kept.
            write_ogg(path, audio, name)
            back, _ = soundfile.read(path)
            if abs(loudness(back) - target) > LOUDNESS_TOLERANCE_DB / 4:
                def heard(db):
                    write_ogg(path, audio * 10 ** (db / 20), name)
                    return abs(loudness(soundfile.read(path)[0]) - target)
                best = min(np.arange(-10, 11) / 10, key=heard)
                write_ogg(path, audio * 10 ** (best / 20), name)
                back, _ = soundfile.read(path)
            heard_at[f"{set_name}/{name}"] = (loudness(back), peak_db(back))
    for name, (lufs, peak) in heard_at.items():
        if abs(lufs - target) > LOUDNESS_TOLERANCE_DB:
            problems.append(f"{name} is {lufs:.1f} LUFS, not {target:.1f}")
        if peak > 0:
            problems.append(f"{name} clips: its peak is {peak:.1f} dBFS")
    spread = [lufs for lufs, _ in heard_at.values()]
    print(f"{len(heard_at)} sounds at {target:.1f} LUFS: {min(spread):.2f} to {max(spread):.2f}")
    made = {set_name: sorted(own) for set_name, own in made.items()}
    TABLE.parent.mkdir(parents=True, exist_ok=True)
    TABLE.write_text(rust_table(made, feel), encoding="utf-8", newline="\n")
    if problems:
        sys.exit("\n".join(problems))


if __name__ == "__main__":
    main()
