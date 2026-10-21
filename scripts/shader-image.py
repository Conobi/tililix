#!/usr/bin/env python3
"""Print an image as a `#pragma tililix image` block for a Tililix shader.

Usage:
    python3 scripts/shader-image.py <image> --name rocks --size 256 [--line 128]
        [--format r8|rgba8|indexed] [--colours 32] [--flatten 32] [--seam]

The image is converted to greyscale luminance (`r8`, the default), kept in
colour as sRGB R, G, B, A bytes (`rgba8`, sampled as linear light), or reduced
to a palette of --colours sRGB colours (`indexed`, default 32, opaque; about a
sixth of rgba8's text at 32 colours), and resized whole to size x size
(Lanczos), so a source that tiles seamlessly still tiles: cropping instead
would cut the pattern mid-period and leave a seam at the wrap.
The block (one size line, palette lines for indexed, then data lines, top row
first) goes to stdout; paste it after the shader's `#pragma tililix` marker.
Data lines hold --line bytes as hex (r8, rgba8) or --line base64 characters of
packed indices (indexed).

--flatten R removes the picture's broad light and dark patches (painted bands,
vignetting), broader than about R texels at the output size: the eye finds a
tile's repeats by those, not by its small features.

--seam closes a step in brightness at the wrap (one edge of the picture a few
levels darker than the opposite one) and resizes wrap-aware, for a source that
tiles in shape but not quite in tone. With rgba8 it closes every step, in each
channel, so a picture whose edges do not match in shape tiles too: features cut
at the wrap blend into the ones across it, the inside is left as is.

--flatten works on grey levels, so it is refused with rgba8 and indexed.
indexed resizes (and closes the wrap, with --seam) as rgba8 does, then picks
the palette by median cut refined by k-means, without dithering: dither noise
would cost bits and shimmer once the texture is filtered.
"""

import argparse
import base64
import re
import sys

from PIL import Image

MAX_SIDE = 512
NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_]*\Z")


def flattened(grey: Image.Image, radius: float) -> bytes:
    """`grey` minus its Gaussian blur of standard deviation `radius` px, rescaled to its old
    mean and spread.

    The blur is a product in the Fourier domain, a circular convolution: it wraps as the
    texture does, so the result still tiles without a seam. Matching the standard
    deviation, not the min and max, keeps the gradient map's stops on the same tones;
    the few texels pushed past 0 or 255 are clipped.
    """
    import numpy

    texels = numpy.asarray(grey, dtype=numpy.float64)
    fy = numpy.fft.fftfreq(texels.shape[0])[:, None]
    fx = numpy.fft.fftfreq(texels.shape[1])[None, :]
    gaussian = numpy.exp(-2.0 * (numpy.pi * radius) ** 2 * (fx * fx + fy * fy))
    blur = numpy.fft.ifft2(numpy.fft.fft2(texels) * gaussian).real
    detail = texels - blur
    detail *= texels.std() / max(detail.std(), 1e-9)
    out = numpy.clip(numpy.rint(detail - detail.mean() + texels.mean()), 0, 255)
    return out.astype(numpy.uint8).tobytes()


def seamless(grey: Image.Image, size: int) -> Image.Image:
    """`grey` with the step in tone at its wrap spread over the whole picture, resized to
    size x size.

    Along each axis, the jump from the last row or column to the first, smoothed along the
    edge (circular Gaussian, 5 % of the side) so no stripes are added, is cancelled by a
    linear ramp across the picture: half added at one edge, half taken at the other. The
    ramp is far broader than any feature, so the stones are untouched. The resize is
    wrap-aware (see wrap_resized()).
    """
    import numpy

    texels = numpy.array(grey, dtype=numpy.float64)
    for axis in (0, 1):
        moved = numpy.moveaxis(texels, axis, 0)  # a view: the ramp runs along axis 0
        jump = moved[-1] - moved[0]
        f = numpy.fft.fftfreq(jump.size)
        sigma = 0.05 * jump.size
        smooth = numpy.exp(-2.0 * (numpy.pi * sigma * f) ** 2)
        jump = numpy.fft.ifft(numpy.fft.fft(jump) * smooth).real
        ramp = numpy.linspace(0.5, -0.5, moved.shape[0])[:, None]
        moved += ramp * jump[None, :]
    return wrap_resized(texels, size)


def periodic(colour: Image.Image, size: int) -> Image.Image:
    """`colour` (RGBA) with every step at its wrap cancelled, resized to size x size.

    seamless() generalised to each frequency along the edge: the picture minus the smooth
    image whose Laplacian is the wrap's jump (Moisan's periodic + smooth decomposition,
    one FFT solve per channel). The jump's mean along an edge is cancelled by the same
    linear ramp across the whole picture; a jump that varies over n texels along the edge
    is cancelled over about n texels from it, so a stone cut at the wrap blends into the
    one across it while the inside keeps its every gradient. A colour picture needs this:
    its wrap mismatches in shape, not just in tone. Works on the stored sRGB values, the
    scale steps are seen in; alpha too, which an opaque picture leaves untouched. The
    resize is wrap-aware (see wrap_resized()).
    """
    import numpy

    texels = numpy.array(colour, dtype=numpy.float64)
    rows, cols = texels.shape[:2]
    jump = numpy.zeros_like(texels)
    jump[0] += texels[-1] - texels[0]
    jump[-1] -= texels[-1] - texels[0]
    jump[:, 0] += texels[:, -1] - texels[:, 0]
    jump[:, -1] -= texels[:, -1] - texels[:, 0]
    fy = numpy.cos(2.0 * numpy.pi * numpy.arange(rows) / rows)[:, None]
    fx = numpy.cos(2.0 * numpy.pi * numpy.arange(cols) / cols)[None, :]
    laplacian = 2.0 * fy + 2.0 * fx - 4.0
    laplacian[0, 0] = 1.0  # the mean: kept, not solved for
    smooth = numpy.fft.fft2(jump, axes=(0, 1)) / laplacian[..., None]
    smooth[0, 0] = 0.0
    texels -= numpy.fft.ifft2(smooth, axes=(0, 1)).real
    return wrap_resized(texels, size)


def wrap_resized(texels, size: int) -> Image.Image:
    """`texels` (float, rows x columns [x channels]) rounded to bytes and resized to
    size x size on a 3 x 3 tiling, keeping the centre, so Lanczos reads across the wrap
    instead of clamping at the edge."""
    import numpy

    texels = numpy.clip(numpy.rint(texels), 0, 255).astype(numpy.uint8)
    tiled = Image.fromarray(numpy.tile(texels, (3, 3) + (1,) * (texels.ndim - 2)))
    big = tiled.resize((3 * size, 3 * size), Image.Resampling.LANCZOS)
    return big.crop((size, size, 2 * size, 2 * size))


def pragma_block(
    path: str,
    name: str,
    size: int,
    per_line: int,
    flatten: float = 0.0,
    seam: bool = False,
    image_format: str = "r8",
    colours: int = 32,
) -> str:
    """The pragma lines of `path` as an `image_format` image, `per_line` bytes (or base64
    characters, for indexed) per data line. For r8, `seam` first closes its tone step at
    the wrap (see seamless()), `flatten` > 0 then removes its patches broader than that
    many texels (see flattened()); rgba8 and indexed take `seam` (see periodic()) but not
    `flatten`."""
    if image_format in ("rgba8", "indexed"):
        with Image.open(path) as image:
            colour = image.convert("RGBA")
            if seam:
                colour = periodic(colour, size)
            else:
                colour = colour.resize((size, size), Image.Resampling.LANCZOS)
            if image_format == "indexed":
                return indexed_lines(name, size, colour, colours, per_line)
            return block_lines(name, size, image_format, colour.tobytes(), per_line)
    with Image.open(path) as image:
        grey = image.convert("L")
        if seam:
            grey = seamless(grey, size)
        else:
            grey = grey.resize((size, size), Image.Resampling.LANCZOS)
        texels = flattened(grey, flatten) if flatten > 0 else grey.tobytes()
    return block_lines(name, size, image_format, texels, per_line)


def block_lines(name: str, size: int, image_format: str, texels: bytes, per_line: int) -> str:
    """The pragma text: the size line, then `texels` as hex, `per_line` bytes a line."""
    lines = [f"#pragma tililix image {name} size {size}x{size} format {image_format}"]
    for start in range(0, len(texels), per_line):
        lines.append(f"#pragma tililix image {name} data {texels[start:start + per_line].hex()}")
    return "\n".join(lines) + "\n"


def indexed_lines(name: str, size: int, colour: Image.Image, colours: int, per_line: int) -> str:
    """The pragma text of `colour` reduced to at most `colours` colours: the size line,
    the palette (sRGB RRGGBB, 16 a line), then the indices, ceil(log2(palette)) bits each,
    packed MSB-first row by row, as unpadded base64 with `-` for `/`, `per_line`
    characters a line.

    Quantised on the stored sRGB values, the scale the eye compares colours in.
    """
    quantised = colour.convert("RGB").quantize(
        colors=colours,
        method=Image.Quantize.MEDIANCUT,
        kmeans=4,
        dither=Image.Dither.NONE,
    )
    indices = quantised.tobytes()
    count = max(2, max(indices) + 1)
    palette = (quantised.getpalette() + [0] * 6)[: 3 * count]
    bits = (count - 1).bit_length()
    stream = "".join(format(index, f"0{bits}b") for index in indices)
    stream += "0" * (-len(stream) % 8)
    packed = int(stream, 2).to_bytes(len(stream) // 8, "big")
    text = base64.b64encode(packed).decode("ascii").rstrip("=").replace("/", "-")
    lines = [f"#pragma tililix image {name} size {size}x{size} format indexed"]
    entries = [bytes(palette[i : i + 3]).hex() for i in range(0, len(palette), 3)]
    for start in range(0, len(entries), 16):
        lines.append(f"#pragma tililix image {name} palette {' '.join(entries[start:start + 16])}")
    for start in range(0, len(text), per_line):
        lines.append(f"#pragma tililix image {name} data {text[start:start + per_line]}")
    return "\n".join(lines) + "\n"


def main() -> int:
    """Parse arguments, print the block; exit 2 on a bad argument."""
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("image", help="source image (any format Pillow reads)")
    parser.add_argument("--name", required=True, help="GLSL sampler name")
    parser.add_argument("--size", type=int, required=True, help=f"side in texels, 1..{MAX_SIDE}")
    parser.add_argument(
        "--line",
        type=int,
        default=128,
        help="bytes (r8, rgba8) or base64 characters (indexed) per data line (default 128)",
    )
    parser.add_argument(
        "--format",
        choices=("r8", "rgba8", "indexed"),
        default="r8",
        help="r8: greyscale luminance (default); rgba8: sRGB colour and alpha; "
        "indexed: a palette of --colours sRGB colours, opaque",
    )
    parser.add_argument(
        "--colours",
        type=int,
        help="palette size for --format indexed, 2..256 (default 32)",
    )
    parser.add_argument(
        "--flatten",
        type=float,
        default=0.0,
        help="remove light and dark patches broader than this many texels (default 0: off)",
    )
    parser.add_argument(
        "--seam",
        action="store_true",
        help="close a step in tone at the wrap, and resize wrap-aware",
    )
    args = parser.parse_args()
    if not NAME.match(args.name):
        parser.error("--name must be a GLSL identifier")
    if not 1 <= args.size <= MAX_SIDE:
        parser.error(f"--size must be 1..{MAX_SIDE}")
    if args.line < 1:
        parser.error("--line must be at least 1")
    if args.flatten < 0:
        parser.error("--flatten must be 0 or more")
    if args.format != "r8" and args.flatten > 0:
        parser.error(f"--flatten works on grey levels; drop it for --format {args.format}")
    if args.colours is not None and args.format != "indexed":
        parser.error("--colours is for --format indexed")
    colours = 32 if args.colours is None else args.colours
    if not 2 <= colours <= 256:
        parser.error("--colours must be 2..256")
    block = pragma_block(
        args.image, args.name, args.size, args.line, args.flatten, args.seam, args.format, colours
    )
    sys.stdout.write(block)
    return 0


if __name__ == "__main__":
    sys.exit(main())
