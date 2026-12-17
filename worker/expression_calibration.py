"""Perceptual FACS curves, co-activation suppression, and 3D corneal gaze for G8/G9."""
import math

EXPRESSION_CALIBRATION_MODES = ('linear', 'perceptual')
EXPRESSION_NOISE_FLOOR = 0.025
EXPRESSION_COACTIVATION_JAW_LIP = 0.45
EXPRESSION_COACTIVATION_BLINK_SQUINT = 0.35
EXPRESSION_COACTIVATION_SMILE_FROWN = 0.50
EXPRESSION_GAZE_MAX_YAW_DEG = 16.0
EXPRESSION_GAZE_MAX_PITCH_DEG = 12.0
EXPRESSION_GAZE_3D_BLEND = 0.45
EXPRESSION_GAZE_CORNEAL_RADIUS_RATIO = 0.42
EXPRESSION_YAW_CONFIDENCE_START_DEG = 35.0
EXPRESSION_YAW_CONFIDENCE_END_DEG = 75.0

# Per-region (gamma, gain) perceptual curves for Genesis 9 (FACS) and Genesis 8 (eCTRL).
# gamma < 1 lifts compressed MediaPipe mid-to-high blendshapes while deadzone keeps neutral clean.
_REGION_CURVES = {
    'g9': {
        'brows': (0.86, 1.04),
        'eyes': (0.88, 1.02),
        'mouth': (0.84, 1.05),
        'cheeks': (0.90, 1.02),
        'gaze': (0.92, 1.00),
    },
    'g8': {
        'brows': (0.84, 1.06),
        'eyes': (0.86, 1.03),
        'mouth': (0.88, 0.98),
        'cheeks': (0.88, 1.04),
        'gaze': (0.92, 1.00),
    },
}

# Action-specific overrides where MediaPipe's linear response diverges most from Genesis morphs.
_ACTION_CURVES = {
    'g9': {
        'eyeBlinkLeft': (0.80, 1.06),
        'eyeBlinkRight': (0.80, 1.06),
        'jawOpen': (0.85, 1.04),
        'mouthSmileLeft': (0.82, 1.06),
        'mouthSmileRight': (0.82, 1.06),
        'tongueOut': (0.90, 1.00),
    },
    'g8': {
        'eyeBlinkLeft': (0.80, 1.05),
        'eyeBlinkRight': (0.80, 1.05),
        'jawOpen': (0.92, 0.94),
        'mouthSmileLeft': (0.84, 1.02),
        'mouthSmileRight': (0.84, 1.02),
        'tongueOut': (0.90, 1.00),
    },
}

_EYE_LANDMARKS = {
    'Left': dict(outer=263, inner=362, upper=386, lower=374, iris=473),
    'Right': dict(outer=33, inner=133, upper=159, lower=145, iris=468),
}


def _rig_family(rig_id): return 'g9' if rig_id == 'g9' else 'g8'
def _clamp(v, lo, hi): return lo if v < lo else hi if v > hi else v
def _sub(a, b): return (a[0] - b[0], a[1] - b[1], a[2] - b[2])
def _dot(a, b): return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
def _norm(v): return math.sqrt(_dot(v, v))
def _scale(v, s): return (v[0] * s, v[1] * s, v[2] * s)


def _action_region(action):
    if action.startswith('brow'): return 'brows'
    if action.startswith('eyeLook'): return 'gaze'
    if action.startswith('eye'): return 'eyes'
    if action.startswith(('cheek', 'nose')): return 'cheeks'
    return 'mouth'


def _smoothstep(edge0, edge1, x):
    if edge1 <= edge0: return 1.0 if x >= edge1 else 0.0
    t = _clamp((x - edge0) / (edge1 - edge0), 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def apply_facs_curve(action, value, rig_id='g9', noise_floor=EXPRESSION_NOISE_FLOOR):
    """Apply soft-knee deadzone and perceptual FACS response curve for G8/G9."""
    v = float(value)
    if not math.isfinite(v) or v <= 0.0: return 0.0
    if v > 1.0: return _clamp(v, 0.0, 1.5)
    gate = _smoothstep(noise_floor * 0.4, noise_floor * 2.2, v)
    effective = max(0.0, (v - noise_floor * 0.5) / max(1e-6, 1.0 - noise_floor * 0.5))
    family = _rig_family(rig_id)
    gamma, gain = _ACTION_CURVES[family].get(action, _REGION_CURVES[family][_action_region(action)])
    return _clamp(gate * (effective ** gamma) * gain, 0.0, 1.0)


def suppress_coactivations(actions, rig_id='g9'):
    """Dampen anatomically redundant or conflicting co-activated morphs."""
    out = dict(actions)
    jaw = float(out.get('jawOpen', 0.0))
    jaw_lip_k = EXPRESSION_COACTIVATION_JAW_LIP * (1.05 if _rig_family(rig_id) == 'g8' else 1.0)
    if jaw > 0.05:
        damp = max(0.25, 1.0 - jaw_lip_k * min(1.0, jaw))
        for key in ('mouthLowerDownLeft', 'mouthLowerDownRight'):
            if key in out: out[key] = float(out[key]) * damp
        if 'mouthClose' in out and jaw > 0.25:
            out['mouthClose'] = float(out['mouthClose']) * max(0.0, 1.0 - 0.8 * jaw)
    for side in ('Left', 'Right'):
        blink = float(out.get('eyeBlink' + side, 0.0))
        if blink > 0.2:
            if 'eyeWide' + side in out:
                out['eyeWide' + side] = float(out['eyeWide' + side]) * max(0.0, 1.0 - 1.4 * blink)
            if 'eyeSquint' + side in out:
                out['eyeSquint' + side] = float(out['eyeSquint' + side]) * max(0.35, 1.0 - EXPRESSION_COACTIVATION_BLINK_SQUINT * min(1.0, blink))
        smile, frown = float(out.get('mouthSmile' + side, 0.0)), float(out.get('mouthFrown' + side, 0.0))
        if smile > 0.1 and frown > 0.1:
            if smile >= frown:
                out['mouthFrown' + side] = frown * max(0.0, 1.0 - EXPRESSION_COACTIVATION_SMILE_FROWN * smile)
            else:
                out['mouthSmile' + side] = smile * max(0.0, 1.0 - EXPRESSION_COACTIVATION_SMILE_FROWN * frown)
    return out


def _signed_head_yaw_deg(matrix):
    """Return signed head yaw in degrees from a 4x4 column-major face matrix."""
    if not matrix or len(matrix) != 16: return 0.0
    return math.degrees(math.atan2(float(matrix[8]), float(matrix[10])))


def head_yaw_deg(matrix):
    """Return absolute head yaw in degrees from a 4x4 column-major face matrix."""
    return abs(_signed_head_yaw_deg(matrix))


def _to_head_local(point, matrix):
    """Transform image-space landmark (x, y-down, z) into head-local Y-up frame."""
    px, py, pz = float(point[0]), -float(point[1]), -float(point[2])
    if not matrix or len(matrix) != 16: return (px, py, pz)
    return (
        matrix[0] * px + matrix[1] * py + matrix[2] * pz,
        matrix[4] * px + matrix[5] * py + matrix[6] * pz,
        matrix[8] * px + matrix[9] * py + matrix[10] * pz,
    )


def _eye_visibility_weights(matrix, actions=None, apertures=None):
    """Weight Left/Right eye reliability by head yaw foreshortening and eyelid openness."""
    signed_yaw = _signed_head_yaw_deg(matrix)
    yaw_penalty = 0.75 * _smoothstep(10.0, 45.0, abs(signed_yaw))
    w_left = (1.0 - yaw_penalty) if signed_yaw > 0.0 else 1.0
    w_right = (1.0 - yaw_penalty) if signed_yaw < 0.0 else 1.0
    if actions:
        w_left *= max(0.15, 1.0 - 0.85 * _clamp(float(actions.get('eyeBlinkLeft', 0.0)), 0.0, 1.0))
        w_right *= max(0.15, 1.0 - 0.85 * _clamp(float(actions.get('eyeBlinkRight', 0.0)), 0.0, 1.0))
    if apertures:
        w_left *= max(0.2, _smoothstep(0.06, 0.20, apertures.get('Left', 0.25)))
        w_right *= max(0.2, _smoothstep(0.06, 0.20, apertures.get('Right', 0.25)))
    total = w_left + w_right
    if total <= 1e-6:
        return 0.5, 0.5
    return w_left / total, w_right / total


def _enforce_conjugate_gaze_actions(actions, matrix=None, max_vergence_norm=0.06):
    """Keep binocular eyeLook* actions conjugate so eyes never extract cross-eyed or wall-eyed."""
    out = dict(actions)
    w_left, w_right = _eye_visibility_weights(matrix, out)
    l_h = float(out.get('eyeLookOutLeft', 0.0)) - float(out.get('eyeLookInLeft', 0.0))
    r_h = float(out.get('eyeLookInRight', 0.0)) - float(out.get('eyeLookOutRight', 0.0))
    conj_h = w_left * l_h + w_right * r_h
    l_h_clamped = _clamp(conj_h + _clamp(l_h - conj_h, -max_vergence_norm, max_vergence_norm), -1.0, 1.0)
    r_h_clamped = _clamp(conj_h + _clamp(r_h - conj_h, -max_vergence_norm, max_vergence_norm), -1.0, 1.0)

    l_v = float(out.get('eyeLookUpLeft', 0.0)) - float(out.get('eyeLookDownLeft', 0.0))
    r_v = float(out.get('eyeLookUpRight', 0.0)) - float(out.get('eyeLookDownRight', 0.0))
    conj_v = w_left * l_v + w_right * r_v
    l_v_clamped = _clamp(conj_v + _clamp(l_v - conj_v, -max_vergence_norm * 0.5, max_vergence_norm * 0.5), -1.0, 1.0)
    r_v_clamped = _clamp(conj_v + _clamp(r_v - conj_v, -max_vergence_norm * 0.5, max_vergence_norm * 0.5), -1.0, 1.0)

    out['eyeLookOutLeft'] = max(0.0, l_h_clamped)
    out['eyeLookInLeft'] = max(0.0, -l_h_clamped)
    out['eyeLookInRight'] = max(0.0, r_h_clamped)
    out['eyeLookOutRight'] = max(0.0, -r_h_clamped)
    out['eyeLookUpLeft'] = max(0.0, l_v_clamped)
    out['eyeLookDownLeft'] = max(0.0, -l_v_clamped)
    out['eyeLookUpRight'] = max(0.0, r_v_clamped)
    out['eyeLookDownRight'] = max(0.0, -r_v_clamped)
    return out


def project_corneal_gaze(landmarks, matrix, actions=None):
    """Project 3D iris landmarks onto each eye's frontal tangent plane with conjugate coupling."""
    if not landmarks or len(landmarks) < 478: return None
    yaw_abs = head_yaw_deg(matrix)
    if yaw_abs > EXPRESSION_YAW_CONFIDENCE_END_DEG: return None
    raw_angles, apertures = {}, {}
    for side, idx in _EYE_LANDMARKS.items():
        outer = _to_head_local(landmarks[idx['outer']], matrix)
        inner = _to_head_local(landmarks[idx['inner']], matrix)
        upper = _to_head_local(landmarks[idx['upper']], matrix)
        lower = _to_head_local(landmarks[idx['lower']], matrix)
        iris = _to_head_local(landmarks[idx['iris']], matrix)
        # Project eye horizontal axis onto the head-frontal XY plane so skull curvature
        # (outer corner deeper in Z than inner corner) never creates fake cross-eyed dx.
        axis_xy = (outer[0] - inner[0], outer[1] - inner[1], 0.0)
        eye_width = _norm(axis_xy)
        if eye_width < 1e-3: return None
        u_out = _scale(axis_xy, 1.0 / eye_width)
        v_up = (-u_out[1], u_out[0], 0.0)
        if v_up[1] < 0.0: v_up = _scale(v_up, -1.0)
        canthus_center = (0.5 * (outer[0] + inner[0]), 0.5 * (outer[1] + inner[1]), 0.5 * (outer[2] + inner[2]))
        lid_center = (0.5 * (upper[0] + lower[0]), 0.5 * (upper[1] + lower[1]), 0.5 * (upper[2] + lower[2]))
        aperture_ratio = abs(_dot(_sub(upper, lower), v_up)) / eye_width
        apertures[side] = aperture_ratio
        lid_blend = _smoothstep(0.10, 0.24, aperture_ratio)
        vert_center = (
            canthus_center[0] * (1.0 - lid_blend) + lid_center[0] * lid_blend,
            canthus_center[1] * (1.0 - lid_blend) + lid_center[1] * lid_blend,
            canthus_center[2] * (1.0 - lid_blend) + lid_center[2] * lid_blend,
        )
        radius = EXPRESSION_GAZE_CORNEAL_RADIUS_RATIO * eye_width
        dx = _dot(_sub(iris, canthus_center), u_out)
        dy = _dot(_sub(iris, vert_center), v_up)
        dz = max(radius * 0.25, radius + (iris[2] - canthus_center[2]))
        raw_angles[side] = dict(
            yawDeg=math.degrees(math.atan2(dx, dz)),
            pitchDeg=math.degrees(math.atan2(dy, dz)),
        )
    w_left, w_right = _eye_visibility_weights(matrix, actions, apertures)
    left_dir_yaw = raw_angles['Left']['yawDeg']
    right_dir_yaw = -raw_angles['Right']['yawDeg']
    conj_yaw = w_left * left_dir_yaw + w_right * right_dir_yaw
    conj_pitch = w_left * raw_angles['Left']['pitchDeg'] + w_right * raw_angles['Right']['pitchDeg']
    max_vergence_deg = 1.5
    angles, actions_out = {}, {}
    for side, raw_dir in (('Left', left_dir_yaw), ('Right', right_dir_yaw)):
        coupled_dir = conj_yaw + _clamp(raw_dir - conj_yaw, -max_vergence_deg, max_vergence_deg)
        yaw_deg = coupled_dir if side == 'Left' else -coupled_dir
        pitch_deg = conj_pitch + _clamp(raw_angles[side]['pitchDeg'] - conj_pitch, -1.5, 1.5)
        angles[side] = dict(yawDeg=yaw_deg, pitchDeg=pitch_deg)
        h_norm = _clamp(yaw_deg / EXPRESSION_GAZE_MAX_YAW_DEG, -1.0, 1.0)
        v_norm = _clamp(pitch_deg / EXPRESSION_GAZE_MAX_PITCH_DEG, -1.0, 1.0)
        actions_out['eyeLookOut' + side] = max(0.0, h_norm)
        actions_out['eyeLookIn' + side] = max(0.0, -h_norm)
        actions_out['eyeLookUp' + side] = max(0.0, v_norm)
        actions_out['eyeLookDown' + side] = max(0.0, -v_norm)
    confidence = 1.0 - _smoothstep(EXPRESSION_YAW_CONFIDENCE_START_DEG, EXPRESSION_YAW_CONFIDENCE_END_DEG, yaw_abs)
    return dict(actions=actions_out, angles=angles, confidence=confidence)


def calibrate_actions(observed, rig_id='g9', *, landmarks=None, matrix=None, adjustments=None, neutral_regions=None):
    """Run perceptual calibration: curves, co-activation suppression, and 3D corneal gaze."""
    overrides, neutrals = adjustments or {}, set(neutral_regions or ())
    calibrated = {}
    for action, raw in observed.items():
        if _action_region(action) in neutrals: calibrated[action] = 0.0
        elif action in overrides: calibrated[action] = float(raw)
        else: calibrated[action] = apply_facs_curve(action, raw, rig_id)
    suppressed = suppress_coactivations(calibrated, rig_id)
    for action in overrides:
        if action in calibrated and _action_region(action) not in neutrals:
            suppressed[action] = calibrated[action]
    has_gaze_override = any(a.startswith('eyeLook') for a in overrides)
    if 'gaze' not in neutrals:
        gaze_3d = project_corneal_gaze(landmarks, matrix, suppressed)
        if gaze_3d is not None:
            blend = EXPRESSION_GAZE_3D_BLEND * gaze_3d['confidence']
            for action, val_3d in gaze_3d['actions'].items():
                if action in overrides or action not in suppressed: continue
                suppressed[action] = _clamp((1.0 - blend) * suppressed[action] + blend * val_3d, 0.0, 1.0)
        if not has_gaze_override:
            suppressed = _enforce_conjugate_gaze_actions(suppressed, matrix)
    return suppressed
