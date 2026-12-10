"""Check logo transparency, clean contours, and packaged icon consistency."""

import runpy
import struct
import unittest
from pathlib import Path

icons = runpy.run_path(str(Path(__file__).with_name("generate-icons.py")))
assets = icons["OUT_DIR"]


class IconTests(unittest.TestCase):
    def test_transparent_background_and_three_clean_shapes(self):
        size = 128
        raw = icons["render_rgba"](size)
        stride = size * 4 + 1

        def pixel(x, y):
            offset = y * stride + 1 + x * 4
            return raw[offset:offset + 4]

        for x, y in ((0, 0), (127, 0), (0, 127), (127, 127), (69, 73)):
            self.assertEqual(pixel(x, y), bytes(4))
        self.assertEqual(pixel(50, 45), bytes((36, 89, 245, 255)))
        self.assertTrue(any(0 < pixel(x, y)[3] < 255
                            for y in range(size) for x in range(size)))
        remaining = {(x, y) for y in range(size) for x in range(size) if pixel(x, y)[3]}
        components = 0
        while remaining:
            components += 1
            pending = [remaining.pop()]
            while pending:
                x, y = pending.pop()
                for neighbor in ((x-1, y), (x+1, y), (x, y-1), (x, y+1)):
                    if neighbor in remaining:
                        remaining.remove(neighbor)
                        pending.append(neighbor)
        self.assertEqual(components, 3, "The transparent gaps contain no stray fragments")

    def test_packaged_pngs_match_the_svg(self):
        for size in (128, 256, 512):
            with self.subTest(size=size):
                self.assertEqual((assets / f"saio-{size}.png").read_bytes(),
                                 icons["encode_png"](size))

    def test_windows_logo_fills_canvas_without_stretching(self):
        _, polygons = icons["read_design"]()
        xs, ys = zip(*(point for polygon in polygons for point in polygon))
        aspect = (max(xs) - min(xs)) / (max(ys) - min(ys))
        for size in (16, 32, 48, 64, 128, 256):
            with self.subTest(size=size):
                raw = icons["render_rgba"](size, fit_to_canvas=True)
                stride = size * 4 + 1
                visible = [(x, y) for y in range(size) for x in range(size)
                           if raw[y * stride + 1 + x * 4 + 3]]
                px, py = zip(*visible)
                width = max(px) - min(px) + 1
                height = max(py) - min(py) + 1
                self.assertGreaterEqual(max(width, height), size - 1)
                self.assertAlmostEqual(width / height, aspect, delta=2 / size)
                self.assertLessEqual(abs(min(px) - (size - 1 - max(px))), 1)
                self.assertLessEqual(abs(min(py) - (size - 1 - max(py))), 1)

    def test_windows_icon_contains_all_sizes(self):
        data = (assets / "saio.ico").read_bytes()
        self.assertEqual(struct.unpack_from("<HHH", data), (0, 1, 6))
        for i, size in enumerate((16, 32, 48, 64, 128, 256)):
            width, height, _, _, planes, depth, length, offset = struct.unpack_from(
                "<BBBBHHII", data, 6 + i * 16)
            self.assertEqual((width, height, planes, depth), (size % 256, size % 256, 1, 32))
            self.assertEqual(data[offset:offset + length],
                             icons["encode_png"](size, fit_to_canvas=True))

    def test_macos_icon_contains_all_sizes(self):
        data = (assets / "saio.icns").read_bytes()
        self.assertEqual(struct.unpack_from(">4sI", data), (b"icns", len(data)))
        offset = 8
        for tag, size in ((b"icp4", 16), (b"icp5", 32), (b"icp6", 64),
                          (b"ic07", 128), (b"ic08", 256), (b"ic09", 512)):
            actual_tag, length = struct.unpack_from(">4sI", data, offset)
            self.assertEqual(actual_tag, tag)
            self.assertEqual(data[offset + 8:offset + length], icons["encode_png"](size))
            offset += length
        self.assertEqual(offset, len(data))


if __name__ == "__main__":
    unittest.main()
