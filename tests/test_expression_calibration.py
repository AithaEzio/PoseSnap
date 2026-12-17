import math
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'worker'))
import expression as expr
import expression_calibration as cal
from storage import atomic_json


def _synthetic_eye_landmarks(yaw_head_deg=0.0, left_gaze=(0.0, 0.0), right_gaze=(0.0, 0.0)):
    """Build a 478-point landmark set with rotated head and exact 3D corneal iris positions."""
    pts = [[384.0, 384.0, 0.0] for _ in range(478)]
    rad = math.radians(yaw_head_deg)
    c, s = math.cos(rad), math.sin(rad)
    matrix = [c, 0.0, -s, 0.0, 0.0, 1.0, 0.0, 0.0, s, 0.0, c, 0.0, 0.0, 0.0, 0.0, 1.0]

    def to_image(lx, ly, lz):
        wx = c * lx + s * lz
        wy = ly
        wz = -s * lx + c * lz
        return [384.0 + wx, 384.0 - wy, -wz]

    eye_w = 40.0
    radius = cal.EXPRESSION_GAZE_CORNEAL_RADIUS_RATIO * eye_w
    specs = (
        ('Left', 48.0, 1.0, dict(outer=263, inner=362, upper=386, lower=374, iris=473), left_gaze),
        ('Right', -48.0, -1.0, dict(outer=33, inner=133, upper=159, lower=145, iris=468), right_gaze),
    )
    for _, cx, out_sign, idx, (gy_deg, gp_deg) in specs:
        pts[idx['outer']] = to_image(cx + out_sign * eye_w * 0.5, 20.0, 0.0)
        pts[idx['inner']] = to_image(cx - out_sign * eye_w * 0.5, 20.0, 0.0)
        pts[idx['upper']] = to_image(cx, 28.0, 0.0)
        pts[idx['lower']] = to_image(cx, 12.0, 0.0)
        dx = radius * math.tan(math.radians(gy_deg))
        dy = radius * math.tan(math.radians(gp_deg))
        pts[idx['iris']] = to_image(cx + out_sign * dx, 20.0 + dy, 0.0)
    return pts, matrix


class ExpressionCalibrationTests(unittest.TestCase):
    def setUp(self):
        sandbox = Path(__file__).resolve().parents[1] / 'temp/expression-validation'
        sandbox.mkdir(parents=True, exist_ok=True)
        self.temp = tempfile.TemporaryDirectory(dir=sandbox)
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.image = '0123456789abcdef01234567'
        folder = self.root / 'data/history' / self.image
        folder.mkdir(parents=True)
        (folder / 'source.png').write_bytes(b'fixture')
        (folder / 'thumb.jpg').write_bytes(b'thumb')
        atomic_json(folder / 'image.json', dict(id=self.image, width=800, height=1000, name='fixture.jpg'))
        self.source = dict(
            version=1,
            engine=expr.ENGINE,
            imageId=self.image,
            face=dict(
                id=1,
                box=[100, 100, 400, 600],
                actions={a: 0.0 for a in expr.ACTIONS},
                landmarks=[[100.0, 200.0, 0.0] for _ in range(478)],
                matrix=[1.0, 0, 0, 0, 0, 1.0, 0, 0, 0, 0, 1.0, 0, 0, 0, 0, 1.0],
            ),
            unknown=[],
            warnings=[],
        )

    def _profile(self, rig='g9'):
        names = list(dict.fromkeys(expr.aliases(a, rig)[0] for a in expr.ACTIONS if expr.aliases(a, rig)))
        drivers = [
            dict(
                id=n,
                owner='node:' + n.split('.')[0] if '.XRotate' in n or '.YRotate' in n else 'modifier:' + n,
                property=n.split('.')[1] if '.XRotate' in n or '.YRotate' in n else 'Value',
                label=n,
                min=-30 if 'Rotate' in n else (-1 if rig != 'g9' else 0),
                max=30 if 'Rotate' in n else 1,
                default=0,
                locked=False,
                dependencies=[],
            )
            for n in names
        ]
        return expr.cache_profile(self.root, dict(version=1, rigId=rig, drivers=drivers), rig)

    def test_facs_curve_suppresses_resting_noise_and_is_monotonic(self):
        for rig in ('g8f', 'g9'):
            self.assertEqual(cal.apply_facs_curve('jawOpen', 0.0, rig), 0.0)
            self.assertLess(cal.apply_facs_curve('mouthSmileLeft', 0.015, rig), 0.01)
            prev = 0.0
            for step in range(1, 21):
                val = cal.apply_facs_curve('eyeBlinkLeft', step / 20.0, rig)
                self.assertGreaterEqual(val, prev)
                prev = val
            # Compressed mid-high blink is lifted toward full closure.
            self.assertGreater(cal.apply_facs_curve('eyeBlinkLeft', 0.75, rig), 0.75)
            # Exaggeration > 1.0 passes through bounded up to 1.5.
            self.assertAlmostEqual(cal.apply_facs_curve('jawOpen', 1.25, rig), 1.25)

    def test_coactivation_suppression_prevents_jaw_lip_overopening_and_lid_clash(self):
        out = cal.suppress_coactivations(
            dict(jawOpen=0.8, mouthLowerDownLeft=0.6, mouthLowerDownRight=0.6, eyeBlinkLeft=0.85, eyeWideLeft=0.4, eyeSquintLeft=0.5, mouthSmileRight=0.7, mouthFrownRight=0.3),
            'g9',
        )
        self.assertLess(out['mouthLowerDownLeft'], 0.45)
        self.assertLess(out['mouthLowerDownRight'], 0.45)
        self.assertEqual(out['eyeWideLeft'], 0.0)
        self.assertLess(out['eyeSquintLeft'], 0.4)
        self.assertLess(out['mouthFrownRight'], 0.25)

    def test_corneal_gaze_is_invariant_to_head_yaw_and_rejects_degenerate_landmarks(self):
        pts_frontal, mat_frontal = _synthetic_eye_landmarks(yaw_head_deg=0.0, left_gaze=(12.0, 4.0), right_gaze=(-12.0, 4.0))
        pts_yaw, mat_yaw = _synthetic_eye_landmarks(yaw_head_deg=40.0, left_gaze=(12.0, 4.0), right_gaze=(-12.0, 4.0))
        g_front = cal.project_corneal_gaze(pts_frontal, mat_frontal)
        g_yaw = cal.project_corneal_gaze(pts_yaw, mat_yaw)
        self.assertIsNotNone(g_front)
        self.assertIsNotNone(g_yaw)
        self.assertAlmostEqual(g_front['angles']['Left']['yawDeg'], 12.0, delta=0.5)
        self.assertAlmostEqual(g_yaw['angles']['Left']['yawDeg'], 12.0, delta=0.5)
        self.assertAlmostEqual(g_yaw['actions']['eyeLookOutLeft'], 0.75, delta=0.05)
        self.assertAlmostEqual(g_yaw['actions']['eyeLookInRight'], 0.75, delta=0.05)
        # Degenerate dummy landmarks return None gracefully.
        self.assertIsNone(cal.project_corneal_gaze([[100.0, 200.0, 0.0]] * 478, mat_frontal))
        # Extreme yaw (> 75 deg) returns None.
        pts_ext, mat_ext = _synthetic_eye_landmarks(yaw_head_deg=80.0, left_gaze=(10.0, 0.0), right_gaze=(-10.0, 0.0))
        self.assertIsNone(cal.project_corneal_gaze(pts_ext, mat_ext))

    def test_expression_retarget_perceptual_mode(self):
        self._profile('g9')
        self.source['face']['actions'].update(jawOpen=0.72, mouthLowerDownLeft=0.55, eyeBlinkLeft=0.015)
        self.source['face']['evidence'] = dict(
            passes=2,
            consistency=dict(mouth=0.12),
            supplemental=dict(tongueOut=dict(value=0.6, agreement=0.9, accepted=True, method='mouth-rgb-v1')),
            features=dict(tongueCoverage=0.45),
        )
        normalized = expr.source(self.root, self.source)
        self.assertEqual(normalized['face']['evidence']['supplemental']['tongueOut']['method'], 'mouth-rgb-v1')

        opts_linear = dict(strength=1.0, regions={r: True for r in expr.REGIONS})
        opts_perceptual = dict(opts_linear, calibration='perceptual', adjustments={'eyeBlinkRight': 0.5})
        linear = expr.retarget(self.root, dict(source=self.source, options=opts_linear, rigId='g9'))
        perceptual = expr.retarget(self.root, dict(source=self.source, options=opts_perceptual, rigId='g9'))
        self.assertAlmostEqual(linear['channels']['facs_bs_MouthLowerDownLeft'], 0.55)
        self.assertLess(perceptual['channels']['facs_bs_MouthLowerDownLeft'], linear['channels']['facs_bs_MouthLowerDownLeft'])
        self.assertLess(perceptual['channels']['facs_bs_EyeBlinkLeft'], 0.01)
        # Explicit user adjustment is never distorted by perceptual curve.
        self.assertAlmostEqual(perceptual['channels']['facs_bs_EyeBlinkRight'], 0.5)
        self.assertEqual(expr.validated_target(self.root, dict(expression=perceptual)), perceptual)

    def test_curved_skull_corners_do_not_produce_crosseyed_bias(self):
        pts, mat = _synthetic_eye_landmarks(yaw_head_deg=0.0, left_gaze=(0.0, 0.0), right_gaze=(0.0, 0.0))
        # Real human skull curvature: outer eye corners sit deeper in image +Z than inner corners.
        pts[263][2] += 10.0
        pts[33][2] += 10.0
        # Iris sits slightly closer to the camera (smaller image Z) than the canthus midpoint.
        pts[473][2] -= 6.0
        pts[468][2] -= 6.0
        gaze = cal.project_corneal_gaze(pts, mat)
        self.assertIsNotNone(gaze)
        self.assertLess(gaze['actions']['eyeLookInLeft'], 0.05)
        self.assertLess(gaze['actions']['eyeLookInRight'], 0.05)
        self.assertLess(gaze['actions']['eyeLookOutLeft'], 0.05)
        self.assertLess(gaze['actions']['eyeLookOutRight'], 0.05)

    def test_conjugate_gaze_prevents_divergent_or_crosseyed_extraction(self):
        # Simulate Face 8 / Face 3: MediaPipe predicts divergent raw gaze under yaw/squint.
        pts, mat = _synthetic_eye_landmarks(yaw_head_deg=-25.0, left_gaze=(-12.0, 2.0), right_gaze=(12.0, 2.0))
        observed = {a: 0.0 for a in expr.ACTIONS}
        observed.update(eyeLookOutRight=0.8, eyeLookOutLeft=0.4, eyeLookInLeft=0.0, eyeLookInRight=0.0)
        calibrated = cal.calibrate_actions(observed, 'g8f', landmarks=pts, matrix=mat)
        # Both eyes must look toward person's right (OutRight + InLeft), never wall-eyed.
        self.assertGreater(calibrated['eyeLookOutRight'], 0.30)
        self.assertGreater(calibrated['eyeLookInLeft'], 0.30)
        self.assertLess(abs(calibrated['eyeLookOutRight'] - calibrated['eyeLookInLeft']), 0.15)
        self.assertLess(calibrated['eyeLookOutLeft'], 0.05)

    def test_expression_only_import_does_not_leak_into_pose_history(self):
        from PIL import Image
        import storage
        sample = self.root / 'sample-face.png'
        Image.new('RGB', (120, 120), (140, 110, 100)).save(sample)
        imported = storage.import_image(self.root, dict(path=str(sample), purpose='expression'))
        self.assertTrue(imported['expressionOnly'])
        self.assertEqual([r['id'] for r in storage.history(self.root)], [])
        # Re-importing the same photo in Pose mode promotes it into Pose Extractions history.
        promoted = storage.import_image(self.root, dict(path=str(sample), purpose='pose'))
        self.assertFalse(promoted['expressionOnly'])
        self.assertIn(promoted['id'], [r['id'] for r in storage.history(self.root)])


if __name__ == '__main__':
    unittest.main()
