import unittest
from frame_goal import evaluate


def window(rate="120", source="DLSS REPORTED", base=60, dt=1):
    return f"VICTORY_SIZE_AT_PRESENT_V1,3840,2160;VICTORY_FRAME_V1,{dt},{base},{base},{base},{base},{source},{rate},{base},16.8,17.3,25\n"

surface = "VICTORY_SURFACE_V1,3840,2160\n"


class FrameGoal(unittest.TestCase):
    def run2(self, *lines):
        return evaluate(lines, 0, 2)

    def test_source_separation(self):
        r = self.run2(surface, window(), window())
        self.assertEqual((r["status"], r["base_fps"], r["reported_output_fps"]), ("COUNTER_TARGET_MET", 60, 120))

    def test_estimate_and_unknown_do_not_pass(self):
        for source, rate in [("FSR EST", "240"), ("N/A", "")]:
            r = self.run2(surface, window(rate, source), window(rate, source))
            self.assertEqual(r["status"], "INCONCLUSIVE")
            self.assertIsNone(r["reported_output_fps"])

    def test_mean_above_target_does_not_mask_slow_window(self):
        self.assertEqual(self.run2(surface, window("80"), window("200"))["status"], "BELOW")

    def test_mixed_source_and_resolution_change(self):
        self.assertEqual(self.run2(surface, window(), window("120", "DXGI ID RATE"))["status"], "INCONCLUSIVE")
        self.assertEqual(self.run2(surface, window(), "VICTORY_SURFACE_V1,1280,720", window())["status"], "INCONCLUSIVE")

    def test_no_known_surface_or_missing_time(self):
        self.assertEqual(self.run2(window(), window())["status"], "INCONCLUSIVE")
        self.assertEqual(self.run2(surface, window())["status"], "INCONCLUSIVE")

    def test_quick_resize_away_and_back_invalidates_window(self):
        r = self.run2(surface, window(), "VICTORY_SURFACE_V1,1280,720", surface, window())
        self.assertEqual(r["status"], "INCONCLUSIVE")
        self.assertEqual(self.run2(surface, window(), surface, window())["status"], "COUNTER_TARGET_MET")

    def test_async_row_size_must_be_bound_to_report(self):
        stale = window().replace("3840,2160;", "1280,720;")
        unbound = window().partition(";")[2]
        for row in (stale, unbound):
            self.assertEqual(self.run2(surface, window(), row)["status"], "INCONCLUSIVE")

    def test_warmup_skips_whole_partial_window(self):
        logs = [surface, window("30"), window("55"), window(), window()]
        self.assertEqual(evaluate(logs, 1.5, 2)["status"], "COUNTER_TARGET_MET")

    def test_bad_numbers_are_errors(self):
        for bad in ("nan", "inf", "-1"):
            with self.assertRaises(ValueError):
                self.run2(surface, window(bad), window())


if __name__ == "__main__":
    unittest.main()
