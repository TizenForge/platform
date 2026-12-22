import tempfile
import unittest
from pathlib import Path

from summary import cpu_fields, phases, system, trace


class SystemSamples(unittest.TestCase):
    def test_average_frequency_from_time_in_state(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "display.trace"
            path.write_text(
                "1.000000: marker: sys temp=60 tmu=1 max_khz=1700000 cur_khz=1000000 tis=1700000:10,1000000:5,\n"
                "2.000000: marker: sys temp=64 tmu=2 max_khz=1500000 cur_khz=1700000 tis=1700000:40,1000000:95,\n"
            )
            samples = system(path)
        self.assertEqual(
            cpu_fields(samples, 1000000, 3000000),
            dict(cpu_mhz_avg=1175, cpu_mhz_max_limit=1500, temp_c_max=64, tmu_max=2),
        )
        self.assertEqual(cpu_fields(samples, 1500000, 3000000)["cpu_mhz_avg"], "")


class DisplayTrace(unittest.TestCase):
    def read(self, lines, count):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "display.trace"
            path.write_text(f"# entries-in-buffer/entries-written: {count}\n" + "\n".join(lines))
            return trace(path)

    def test_waits_duplicates_and_second_display(self):
        lines = [
            "1.000000: marker: launch",
            "1.001000: drm_vblank_event_queued: file=a, crtc=0, seq=42",
            "1.010000: drm_vblank_event_delivered: file=a, crtc=0, seq=42",
            "1.011000: drm_vblank_event_delivered: file=a, crtc=1, seq=44",
            "1.020000: drm_vblank_event_delivered: file=a, crtc=0, seq=43",
            "1.020010: drm_vblank_event_delivered: file=a, crtc=0, seq=44",
            "1.030000: marker: gpu_kib=8192",
        ]
        self.assertEqual(self.read(lines, "7/7"), (1000000, [1020000], [(1030000, 8192)]))
        for count in ["7/8", "8/8"]:
            with self.assertRaisesRegex(ValueError, "incomplete"):
                self.read(lines, count)

    def test_phase_boundaries(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            (folder / "display.trace").write_text(
                "# entries-in-buffer/entries-written: 6/6\n"
                "1.000000: marker: launch\n"
                "2.999999: drm_vblank_event_queued: file=a, crtc=0, seq=7\n"
                "3.000000: drm_vblank_event_delivered: file=a, crtc=0, seq=7\n"
                "3.010000: drm_vblank_event_delivered: file=a, crtc=0, seq=8\n"
                "3.050000: drm_vblank_event_delivered: file=a, crtc=0, seq=9\n"
                "4.000000: marker: gpu_kib=8192\n"
            )
            (folder / "media.log").write_text(
                "start=1100000 setup_us=10000\n"
                + "".join(
                    f"phase={i} begin={i+2}000000 end={i+3}000000 cpu_us=1 rss=2 peak=3 tick95=4\n"
                    for i in range(6)
                )
            )
            idle, first, second, *_ = phases(folder)
            self.assertEqual(idle["launch_setup_us"], 110000)
            self.assertEqual(idle["flips"], 0)
            self.assertEqual(first["flips"], 2)
            self.assertEqual(first["gap95_us"], 40000)
            self.assertEqual(first["over30"], 1)
            self.assertEqual(first["mali_max_kib"], "")
            self.assertEqual(second["mali_max_kib"], 8192)
