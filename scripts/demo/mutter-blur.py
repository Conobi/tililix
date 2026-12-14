#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = ["numpy", "pillow"]
# ///
"""Composite a translucent Tililix window over a wallpaper, blurred as Mutter 51.1 blurs it.

Used for the translucent screenshots: the stage photographs the 90 %-opaque window over a black and a
white backdrop (raw/NAME.black.png, raw/NAME.white.png); this script measures the window's true
per-pixel alpha from the pair, draws the wallpaper the way GNOME Shell's compositor blurs what lies
behind a window that asks for a blur (ext-background-effect-v1), and puts the window on top.

Every step cites the Mutter 51.1 source it reproduces (GNOME Shell 51.1 overrides none of the
parameters). Paths are relative to the Mutter tree:

  compositor.c:144-146            radius 24 logical px, saturation 1.25, noise 0.015
  meta-background-effect.c:47     sample padding = ceil(2 * radius)
  meta-background-effect.c:653    blur radius = radius * framebuffer scale (48 device px at 2x)
  meta-background-effect.c:669    source rect = effect rect + padding, clipped to the framebuffer
  clutter-blur.c:228              downscale factor: double while sigma > 6 and the copy is > 256 px
  clutter-blur.c:60-110           the GLSL Gaussian: vertical pass, horizontal pass, linear taps
  clutter-paint-nodes.c:1395-1430 saturation and grain, on the un-premultiplied sRGB values

Usage:
  mutter-blur.py --wallpaper WP --black B --white W --geom "M MT WIN_W WIN_H" --radius R \
      [--popup "X Y W H"] [--scale 2] [--expect-alpha 0.90] OUT
  mutter-blur.py --selftest WP OUT     checks the blur on the wallpaper alone, writes a preview
"""

import argparse
import math
import sys

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

# compositor.c:144-146
BLUR_RADIUS = 24.0  # logical px
BLUR_SATURATION = 1.25
BLUR_NOISE = 0.015
# clutter-blur.c: MIN_DOWNSCALE_SIZE, MAX_SIGMA
MIN_DOWNSCALE_SIZE = 256.0
MAX_SIGMA = 6.0
# The soft shadow of the other shots (lib.sh capture_mask): sigma 10 px, 3 px lower, 33 %.
SHADOW_SIGMA, SHADOW_DY, SHADOW_OPACITY = 10, 3, 0.33


def downscale_factor(width: float, height: float, radius: float) -> float:
    """clutter_blur_calculate_downscale_factor (clutter-blur.c:228)."""
    factor, w, h, sigma = 1.0, width, height, radius / 2.0
    while sigma > MAX_SIGMA and w > MIN_DOWNSCALE_SIZE and h > MIN_DOWNSCALE_SIZE:
        factor *= 2.0
        w, h = width / factor, height / factor
        sigma = radius / (2.0 * factor)
    return factor


def q8(a: np.ndarray) -> np.ndarray:
    """Round to what an RGBA8 texture stores between passes."""
    return np.clip(np.rint(a), 0, 255)


def resample_axis(a: np.ndarray, new: int, axis: int) -> np.ndarray:
    """Bilinear resize along one axis as GL does it: texel centres, clamp to edge.

    The texture covers [0,1] whatever its size, so destination pixel i reads the source at
    (i + 0.5) * old / new - 0.5 (in texel-centre units): the 4x down-copy of clutter-paint-nodes.c
    (a textured rectangle into the smaller framebuffer) averages two texels per axis, the
    up-copy interpolates between four.
    """
    old = a.shape[axis]
    pos = (np.arange(new, dtype=np.float64) + 0.5) * old / new - 0.5
    lo = np.floor(pos).astype(int)
    frac = (pos - lo).astype(np.float32)
    i0, i1 = np.clip(lo, 0, old - 1), np.clip(lo + 1, 0, old - 1)
    shape = [1] * a.ndim
    shape[axis] = new
    frac = frac.reshape(shape)
    return np.take(a, i0, axis=axis) * (1 - frac) + np.take(a, i1, axis=axis) * frac


def gaussian_weights(sigma: float) -> np.ndarray:
    """The taps of the GLSL in clutter-blur.c:60-110, as plain per-texel weights.

    The shader pairs texels (i, i+1) for i = 1, 3, ... n_steps - 1 into one linear-filtered sample
    placed at i + c(i+1) / (c(i) + c(i+1)), weighted c(i) + c(i+1): exactly c(i) on one texel and
    c(i+1) on the next. The incremental coefficients equal exp(-k^2 / 2 sigma^2) / (sqrt(2 pi) sigma).
    The result is divided by the sum of the weights taken, so the kernel is normalised.
    """
    n_steps = int(math.ceil(1.5 * sigma)) * 2
    k = np.arange(-n_steps, n_steps + 1, dtype=np.float64)
    w = np.exp(-0.5 * k * k / (sigma * sigma)) / (math.sqrt(2 * math.pi) * sigma)
    return (w / w.sum()).astype(np.float32)


def blur_axis(a: np.ndarray, sigma: float, axis: int) -> np.ndarray:
    """One pass of the Gaussian, edges clamped (CLAMP_TO_EDGE)."""
    w = gaussian_weights(sigma)
    r = len(w) // 2
    pad = [(0, 0)] * a.ndim
    pad[axis] = (r, r)
    p = np.pad(a, pad, mode="edge")
    out = np.zeros_like(a)
    n = a.shape[axis]
    for i, wi in enumerate(w):
        sl = [slice(None)] * a.ndim
        sl[axis] = slice(i, i + n)
        out += wi * p[tuple(sl)]
    return out


def random_noise(x: np.ndarray, y: np.ndarray) -> np.ndarray:
    """blur_framebuffer_random_noise (clutter-paint-nodes.c:1413), in float32 like the GPU."""
    d = x.astype(np.float32) * np.float32(0.06711056) + y.astype(np.float32) * np.float32(0.00583715)
    f = d - np.floor(d)
    g = np.float32(52.9829189) * f
    return g - np.floor(g)


def mutter_blur(rgb: np.ndarray, radius: float, saturation: float, noise: float) -> np.ndarray:
    """What Mutter paints for a blur region whose source rectangle is `rgb` (H, W, 3, 0..255).

    Downscale copy, vertical then horizontal Gaussian on the small copy, upscale, then the
    saturation and grain fragment snippet. The source rectangle's origin is texcoord 0, so the
    grain cell of a pixel is its (x, y) inside `rgb`.
    """
    h, w, _ = rgb.shape
    f = downscale_factor(w, h, radius)
    sw, sh = max(1, int(math.floor(w / f))), max(1, int(math.floor(h / f)))
    a = rgb.astype(np.float32)
    if f > 1.0:
        a = q8(resample_axis(resample_axis(a, sh, 0), sw, 1))
    sigma = (radius / f) / 2.0
    if sigma > 0.0:
        a = q8(blur_axis(a, sigma, 0))  # VERTICAL pass first
        a = q8(blur_axis(a, sigma, 1))  # then HORIZONTAL
    a = resample_axis(resample_axis(a, h, 0), w, 1) if f > 1.0 else a
    c = np.clip(a / 255.0, 0.0, 1.0)
    luma = c @ np.array([0.299, 0.587, 0.114], dtype=np.float32)
    c = luma[..., None] + (c - luma[..., None]) * np.float32(saturation)  # mix(luma, c, sat)
    if noise > 0.0:
        yy, xx = np.mgrid[0:h, 0:w]
        u = 2.0 * random_noise(xx, yy) - 1.0
        grain = np.float32(0.5) * np.sign(u) * (1.0 - np.sqrt(1.0 - np.abs(u)))
        c = c + (grain * np.float32(noise))[..., None]
    return np.clip(c, 0.0, 1.0) * 255.0


def cover(img: Image.Image, width: int, height: int) -> Image.Image:
    """GNOME's picture-options 'zoom': scale to cover the canvas, centred crop."""
    s = max(width / img.width, height / img.height)
    nw, nh = max(width, round(img.width * s)), max(height, round(img.height * s))
    big = img.convert("RGB").resize((nw, nh), Image.LANCZOS)
    x, y = (nw - width) // 2, (nh - height) // 2
    return big.crop((x, y, x + width, y + height))


def window_mask(width: int, height: int, geom: tuple[int, int, int, int], radius: int) -> np.ndarray:
    """The window's rounded rectangle on the canvas, antialiased (4x supersampled), 0..1."""
    m, mt, ww, wh = geom
    ss = 4
    im = Image.new("L", (width * ss, height * ss), 0)
    ImageDraw.Draw(im).rounded_rectangle(
        (m * ss, mt * ss, (m + ww) * ss - 1, (mt + wh) * ss - 1), radius=radius * ss, fill=255
    )
    return np.asarray(im.resize((width, height), Image.BOX), dtype=np.float32) / 255.0


def blurred_backdrop(wall: np.ndarray, geom: tuple[int, int, int, int], scale: int) -> np.ndarray:
    """The wallpaper blurred as Mutter blurs the area behind the window's blur region."""
    h, w, _ = wall.shape
    m, mt, ww, wh = geom
    radius = BLUR_RADIUS * scale  # meta-background-effect.c:653
    pad = int(math.ceil(radius * 2.0))  # meta-background-effect.c:47
    x0, y0 = max(0, m - pad), max(0, mt - pad)
    x1, y1 = min(w, m + ww + pad), min(h, mt + wh + pad)  # clipped to the framebuffer, :669
    out = wall.copy()
    out[y0:y1, x0:x1] = mutter_blur(wall[y0:y1, x0:x1], radius, BLUR_SATURATION, BLUR_NOISE)
    return out


def shadow_alpha(mask: np.ndarray, scale: int) -> np.ndarray:
    """The soft shadow the other screenshots carry (lib.sh): blurred mask, 3 px lower, 33 %."""
    s = blur_axis(blur_axis(mask, SHADOW_SIGMA * scale, 0), SHADOW_SIGMA * scale, 1)
    return np.roll(s, SHADOW_DY * scale, axis=0) * SHADOW_OPACITY


def measure_alpha(black: np.ndarray, white: np.ndarray) -> np.ndarray:
    """Per-pixel alpha from the window over black (B = alpha * C) and over white (W = B + 255 (1 - alpha))."""
    return np.clip(1.0 - (white - black).mean(axis=2) / 255.0, 0.0, 1.0)


def composite(wall, black, white, geom, radius, scale, popup=None):
    """Wallpaper, shadow, blurred wallpaper inside the window, then the window with its own alpha.

    Returns (rgb 0..255, measured alpha inside the window, the window mask).
    """
    h, w, _ = black.shape
    mask = window_mask(w, h, geom, radius)
    alpha = measure_alpha(black, white)
    # The shot's own pixels count only where the window (or an overhanging popup) is: the stage's
    # compositor leaves nothing else, but the margins must not carry stray pixels into the picture.
    live = np.asarray(Image.fromarray((mask * 255).astype(np.uint8)).filter(ImageFilter.MaxFilter(5)))
    live = live > 0
    if popup is not None:
        px, py, pw, ph = popup
        live[py : py + ph, px : px + pw] = True
    alpha = np.where(live, alpha, 0.0)
    prem = np.where(live[..., None], black, 0.0)  # alpha * C, the colour the window adds
    base = wall.astype(np.float32)
    base = base * (1.0 - shadow_alpha(mask, scale))[..., None]
    blurred = blurred_backdrop(wall.astype(np.float32), geom, scale)
    base = base * (1.0 - mask[..., None]) + blurred * mask[..., None]
    out = prem + (1.0 - alpha[..., None]) * base
    return np.clip(np.rint(out), 0, 255).astype(np.uint8), alpha, mask


def report_alpha(alpha: np.ndarray, mask: np.ndarray, expect: float | None) -> bool:
    """Prints the measured alpha of the window's interior; False when it misses `expect`."""
    inner = np.asarray(Image.fromarray((mask * 255).astype(np.uint8)).filter(ImageFilter.MinFilter(9))) == 255
    vals = alpha[inner]
    q = np.rint(vals * 255).astype(int)
    mode = np.bincount(q).argmax() / 255.0
    print(
        f"alpha inside the window: mode {mode:.3f} ({np.mean(q == np.bincount(q).argmax()):.0%} of pixels), "
        f"median {np.median(vals):.3f}, opaque (>0.98) {np.mean(vals > 0.98):.0%}"
    )
    return expect is None or abs(mode - expect) <= 0.03


def read_ints(text: str, n: int) -> tuple[int, ...]:
    v = tuple(int(t) for t in text.split())
    if len(v) != n:
        raise SystemExit(f"expected {n} integers, got {text!r}")
    return v


def selftest(wallpaper: str, out: str) -> None:
    """Checks the blur chain on the wallpaper alone and writes a preview with a stand-in window."""
    assert downscale_factor(1880, 1280, 48) == 4.0  # the shots: 24 px at 2x, two halvings
    assert downscale_factor(200, 200, 48) == 1.0  # too small to downscale
    assert downscale_factor(1880, 1280, 8) == 1.0  # sigma 4 needs none
    wsum = gaussian_weights(6.0)
    assert len(wsum) == 37 and abs(float(wsum.sum()) - 1.0) < 1e-5  # n_steps 18 -> taps -18..18
    flat = np.full((320, 470, 3), 123.0, dtype=np.float32)
    assert np.allclose(blur_axis(blur_axis(flat, 6.0, 0), 6.0, 1), 123.0, atol=1e-3)  # edges clamp, no darkening
    imp = np.zeros((1, 201, 1), dtype=np.float32)
    imp[0, 100, 0] = 1.0
    spread = blur_axis(imp, 6.0, 1)[0, :, 0]
    std = math.sqrt(float((spread * (np.arange(201) - 100.0) ** 2).sum()))
    assert abs(std - 6.0) < 0.1, std  # the kernel really has sigma 6
    yy, xx = np.mgrid[0:1280, 0:1880]
    u = 2.0 * random_noise(xx, yy) - 1.0
    grain = 0.5 * np.sign(u) * (1.0 - np.sqrt(1.0 - np.abs(u)))
    assert abs(float(grain.mean())) < 0.01 and float(np.abs(grain).max()) <= 0.5  # zero-centred, +-0.0075 at 0.015
    gray = np.full((300, 300, 3), 128.0, dtype=np.float32)
    assert np.allclose(mutter_blur(gray, 0.0, 1.25, 0.0), 128.0, atol=0.01)  # saturation leaves grey alone
    print("selftest: unit checks passed")

    scale, m, ww, wh = 2, 40, 1800, 1200
    wall = np.asarray(cover(Image.open(wallpaper), ww + 2 * m, wh + 2 * m))
    geom = (m, m, ww, wh)
    size = (wh + 2 * m, ww + 2 * m, 3)
    mask = window_mask(size[1], size[0], geom, 30)
    c = np.array([20.0, 24.0, 32.0], dtype=np.float32)  # a dark stand-in pane colour
    black = (0.9 * c) * mask[..., None] * np.ones(size, dtype=np.float32)
    white = black + 255.0 * (1 - 0.9 * mask[..., None])
    rgb, alpha, mask = composite(wall, np.rint(black), np.rint(white), geom, 30, scale)
    ok = report_alpha(alpha, mask, 0.90)
    Image.fromarray(rgb).save(out)
    print(f"selftest: wrote {out}; alpha check {'ok' if ok else 'FAILED'}")
    if not ok:
        sys.exit(3)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--selftest", nargs=2, metavar=("WALLPAPER", "OUT"))
    ap.add_argument("--wallpaper")
    ap.add_argument("--black")
    ap.add_argument("--white")
    ap.add_argument("--geom", help='"MARGIN TOP_MARGIN WIN_W WIN_H", device px, as shots.sh writes raw/NAME.geom')
    ap.add_argument("--radius", type=int, help="window corner radius, device px")
    ap.add_argument("--popup", help='"X Y W H" of an overhanging popup, device px')
    ap.add_argument("--scale", type=int, default=2)
    ap.add_argument("--expect-alpha", type=float, default=None)
    ap.add_argument("out", nargs="?")
    a = ap.parse_args()
    if a.selftest:
        selftest(*a.selftest)
        return
    if not (a.wallpaper and a.black and a.white and a.geom and a.radius and a.out):
        ap.error("--wallpaper --black --white --geom --radius and OUT are required")
    black = np.asarray(Image.open(a.black).convert("RGB"), dtype=np.float32)
    white = np.asarray(Image.open(a.white).convert("RGB"), dtype=np.float32)
    h, w, _ = black.shape
    wall = np.asarray(cover(Image.open(a.wallpaper), w, h))
    popup = read_ints(a.popup, 4) if a.popup else None
    rgb, alpha, mask = composite(wall, black, white, read_ints(a.geom, 4), a.radius, a.scale, popup)
    ok = report_alpha(alpha, mask, a.expect_alpha)
    Image.fromarray(rgb).save(a.out)
    print(f"wrote {a.out}")
    if not ok:
        print(f"alpha is not ~{a.expect_alpha}: the compositor did not blend the window as expected", file=sys.stderr)
        sys.exit(3)


if __name__ == "__main__":
    main()
