"""Synthesizes the shutter sound candidates for snapy (snapy ships no. 5,
assets/shutter.wav). Usage: python shutter_synth.py <out dir>. Physical-ish synthesis:
filtered noise transients, modal (inharmonic) resonances, a short room.
No square waves, no bit crushing."""
import sys, os
import numpy as np
from scipy.signal import butter, sosfilt
from scipy.io import wavfile

SR = 48000
rng = np.random.default_rng(7)
out_dir = sys.argv[1]
os.makedirs(out_dir, exist_ok=True)


def t(sec):
    return np.arange(int(SR * sec)) / SR


def band(x, lo, hi, order=2):
    return sosfilt(butter(order, [lo, hi], btype="band", fs=SR, output="sos"), x)


def hp(x, f, order=2):
    return sosfilt(butter(order, f, btype="high", fs=SR, output="sos"), x)


def lp(x, f, order=2):
    return sosfilt(butter(order, f, btype="low", fs=SR, output="sos"), x)


def env(n, attack, decay):
    tt = np.arange(n) / SR
    a = np.clip(tt / max(attack, 1e-5), 0, 1)
    return a * np.exp(-np.maximum(tt - attack, 0) / decay)


def noise_burst(dur, lo, hi, attack, decay):
    n = int(SR * dur)
    return band(rng.standard_normal(n), lo, hi) * env(n, attack, decay)


def modes(dur, partials, attack=0.0005):
    """Struck object: (freq, amp, decay) partials with a little detune."""
    tt = t(dur)
    y = np.zeros_like(tt)
    for f, a, d in partials:
        ph = rng.uniform(0, 2 * np.pi)
        y += a * np.sin(2 * np.pi * f * tt + ph) * np.exp(-tt / d)
    return y * np.clip(tt / attack, 0, 1)


def place(total, *parts):
    """parts: (offset_sec, signal, gain)."""
    y = np.zeros(int(SR * total))
    for off, s, g in parts:
        i = int(SR * off)
        n = min(len(s), len(y) - i)
        y[i:i + n] += g * s[:n]
    return y


def mix(*parts):
    """parts: (signal, gain); pads to the longest."""
    n = max(len(p) for p, _ in parts)
    y = np.zeros(n)
    for p, g in parts:
        y[: len(p)] += g * p
    return y


def room(y, size=0.06, mix=0.12, damp=6000):
    n = int(SR * size)
    ir = rng.standard_normal(n) * np.exp(-np.arange(n) / (SR * size / 5))
    ir = lp(ir, damp)
    ir /= np.abs(ir).sum() / 8
    wet = np.convolve(y, ir)[: len(y)]
    return y + mix * wet


def finish(y, name, peak_db=-2.0, fade=0.01):
    y = hp(y, 60)
    nf = int(SR * fade)
    y = y.copy()
    y[-nf:] *= np.linspace(1, 0, nf)
    y = y / np.max(np.abs(y)) * 10 ** (peak_db / 20)
    wavfile.write(os.path.join(out_dir, name), SR, (y * 32767).astype(np.int16))
    print(name, f"{len(y) / SR * 1000:.0f} ms")


# 1. Mirrorless: a crisp, light two-blade shutter. Open and close 38 ms apart.
def blade(gain_low):
    click = noise_burst(0.03, 2500, 9000, 0.0003, 0.004)
    body = modes(0.06, [(1850, 0.5, 0.010), (3120, 0.35, 0.007), (4650, 0.25, 0.005), (7300, 0.15, 0.003)])
    thump = lp(rng.standard_normal(int(SR * 0.03)), 900) * env(int(SR * 0.03), 0.0005, 0.006)
    return mix((click, 1), (body, 0.6), (thump, gain_low))


finish(room(place(0.16, (0.0, blade(0.5), 1.0), (0.038, blade(0.35), 0.75)), mix=0.10), "1-mirrorless.wav")

# 2. Film SLR: mirror slap (low thump + clack), curtain, mirror return. Heavier.
slap = lp(rng.standard_normal(int(SR * 0.08)), 400) * env(int(SR * 0.08), 0.001, 0.018)
clack = mix((noise_burst(0.05, 1200, 7000, 0.0004, 0.008), 1), (modes(0.08, [(980, 0.6, 0.02), (2230, 0.4, 0.012), (3610, 0.3, 0.008)]), 0.7))
curtain = noise_burst(0.03, 3000, 10000, 0.0003, 0.003)
ret = mix((noise_burst(0.04, 900, 5000, 0.001, 0.010), 1), (modes(0.06, [(1150, 0.5, 0.015), (2700, 0.3, 0.008)]), 0.4))
finish(room(place(0.26, (0.0, slap, 1.0), (0.0, clack, 0.9), (0.055, curtain, 0.5), (0.095, ret, 0.6)), size=0.09, mix=0.16), "2-film-slr.wav")

# 3. Glass tap: a modern, clean UI sound. A small glass struck with a soft mallet.
glass = modes(0.45, [(1760, 1.0, 0.11), (4230, 0.45, 0.05), (6980, 0.25, 0.025), (2640, 0.12, 0.07)], attack=0.0012)
tap = noise_burst(0.01, 3000, 12000, 0.0002, 0.0015)
finish(room(place(0.45, (0.0, glass, 1.0), (0.0, tap, 0.3)), size=0.12, mix=0.22, damp=8000), "3-glass-tap.wav", fade=0.08)

# 4. Wood click: a muted woodblock, warm and short.
wood = modes(0.18, [(820, 1.0, 0.035), (2260, 0.5, 0.015), (4430, 0.2, 0.007)], attack=0.0006)
knock = lp(noise_burst(0.02, 400, 5000, 0.0003, 0.003), 4000)
finish(room(place(0.18, (0.0, wood, 1.0), (0.0, knock, 0.5)), mix=0.14), "4-wood-click.wav", fade=0.03)

# 5. Soft snap: an airy shutter for a quiet desk. Breath of noise into a soft double click.
air = noise_burst(0.07, 1500, 6000, 0.012, 0.018)
s1 = mix((noise_burst(0.02, 2000, 8000, 0.0003, 0.0025), 1), (modes(0.03, [(2400, 0.5, 0.006), (5200, 0.3, 0.004)]), 0.4))
finish(room(place(0.14, (0.0, air, 0.35), (0.018, s1, 1.0), (0.05, s1, 0.55)), size=0.05, mix=0.10), "5-soft-snap.wav")

# 6. Studio shutter: mirrorless body plus a tiny electronic confirm chime underneath.
chime = modes(0.35, [(2093, 0.5, 0.08), (3136, 0.3, 0.06), (5270, 0.12, 0.03)], attack=0.004)
finish(room(place(0.35, (0.0, blade(0.4), 1.0), (0.036, blade(0.3), 0.7), (0.06, chime, 0.25)), size=0.1, mix=0.15), "6-studio.wav", fade=0.08)
