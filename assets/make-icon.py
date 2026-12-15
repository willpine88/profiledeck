"""Generate the Windows icon from the toolbar SVG using only Python's standard library."""

import struct
import xml.etree.ElementTree as xml
import zlib
from pathlib import Path


def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


def rounded(x, y, left, top, right, bottom, radius):
    if not (left <= x <= right and top <= y <= bottom):
        return False
    dx = x - min(max(x, left + radius), right - radius)
    dy = y - min(max(y, top + radius), bottom - radius)
    return dx * dx + dy * dy <= radius * radius


def color(value):
    return (*bytes.fromhex(value.removeprefix("#")), 255)


def pixels(size, layers):
    rows = bytearray()
    for y in range(size):
        for x in range(size):
            totals = [0, 0, 0, 0]
            for dy in (0.25, 0.75):
                for dx in (0.25, 0.75):
                    px, py = (x + dx) * 64 / size, (y + dy) * 64 / size
                    for bounds, rgba in reversed(layers):
                        if rounded(px, py, *bounds):
                            for i, c in enumerate(rgba):
                                totals[i] += c
                            break
            if totals[3]:
                rows.extend(round(c * 255 / totals[3]) for c in totals[:3])
                rows.append(round(totals[3] / 4))
            else:
                rows.extend(bytes(4))
    return rows


def png(size, layers):
    rgba = pixels(size, layers)
    rows = b"".join(b"\0" + rgba[start:start + size * 4] for start in range(0, len(rgba), size * 4))
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(rows, 9))
        + chunk(b"IEND", b"")
    )


source = Path(__file__).with_name("profiledeck.svg")
layers = []
for rect in xml.parse(source).getroot():
    x, y, w, h, r = (float(rect.attrib[key]) for key in ("x", "y", "width", "height", "rx"))
    stroke = float(rect.get("stroke-width", 0)) / 2
    if stroke:
        layers.append(((x - stroke, y - stroke, x + w + stroke, y + h + stroke, r + stroke), color(rect.attrib["stroke"])))
    layers.append(((x + stroke, y + stroke, x + w - stroke, y + h - stroke, r - stroke), color(rect.attrib["fill"])))

sizes = (16, 20, 24, 32, 40, 48, 64, 128, 256)
entries, images = bytearray(), bytearray()
for size in sizes:
    data = png(size, layers)
    entries.extend(struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), 6 + 16 * len(sizes) + len(images)))
    images.extend(data)
source.with_suffix(".ico").write_bytes(struct.pack("<HHH", 0, 1, len(sizes)) + entries + images)
source.with_suffix(".rgba").write_bytes(pixels(64, layers))
