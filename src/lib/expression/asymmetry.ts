import { adjustDetail, detailSliders } from './details';
import type { ExpressionOptions, ExpressionSource } from './types';

export const BILATERAL_PAIRS = [
  { id: 'eyeBlink', label: 'Eye closed', leftKey: 'eyeBlinkLeft', rightKey: 'eyeBlinkRight' },
  { id: 'eyeSquint', label: 'Eye squint', leftKey: 'eyeSquintLeft', rightKey: 'eyeSquintRight' },
  { id: 'eyeWide', label: 'Eye opened', leftKey: 'eyeWideLeft', rightKey: 'eyeWideRight' },
  { id: 'mouthSmile', label: 'Mouth smile', leftKey: 'mouthSmileLeft', rightKey: 'mouthSmileRight' },
  { id: 'mouthFrown', label: 'Mouth frown', leftKey: 'mouthFrownLeft', rightKey: 'mouthFrownRight' },
  { id: 'browOuterUp', label: 'Outer brow', leftKey: 'browOuterUpLeft', rightKey: 'browOuterUpRight' },
  { id: 'cheekSquint', label: 'Cheek squint', leftKey: 'cheekSquintLeft', rightKey: 'cheekSquintRight' },
  { id: 'noseSneer', label: 'Nose sneer', leftKey: 'noseSneerLeft', rightKey: 'noseSneerRight' },
] as const;

export interface BilateralDelta {
  id: string;
  label: string;
  left: number;
  right: number;
  delta: number;
  asymmetric: boolean;
}

function clamp01(value: number): number {
  return Math.max(0, Math.min(1, Number.isFinite(value) ? value : 0));
}

export function bilateralDeltas(
  source: ExpressionSource | null,
  options: ExpressionOptions,
  previewActions?: Record<string, number>,
): BilateralDelta[] {
  const merged: Record<string, number> = {
    ...source?.face.actions,
    ...source?.face.extras,
    ...options.adjustments,
  };
  const usePreview = !!previewActions && options.strength > 0.05;
  const readKey = (key: string): number =>
    usePreview && key in previewActions! ? clamp01(previewActions![key] ?? 0) : clamp01(merged[key] ?? 0);
  return BILATERAL_PAIRS.map(pair => {
    const left = readKey(pair.leftKey);
    const right = readKey(pair.rightKey);
    const delta = left - right;
    return {
      id: pair.id,
      label: pair.label,
      left,
      right,
      delta,
      asymmetric: Math.abs(delta) >= 0.08,
    };
  });
}

export function mirrorDetailId(id: typeof detailSliders[number]['id']): typeof detailSliders[number]['id'] | null {
  if (id.endsWith('Left')) return id.replace(/Left$/, 'Right') as typeof detailSliders[number]['id'];
  if (id.endsWith('Right')) return id.replace(/Right$/, 'Left') as typeof detailSliders[number]['id'];
  return null;
}

export function adjustDetailWithMirror(
  id: typeof detailSliders[number]['id'],
  value: number,
  options: ExpressionOptions,
  mirrorLock: boolean,
): ExpressionOptions {
  let next = adjustDetail(id, value, options);
  if (mirrorLock) {
    const twin = mirrorDetailId(id);
    if (twin) next = adjustDetail(twin, value, next);
  }
  return next;
}

export function equalizeEyeAsymmetry(
  source: ExpressionSource | null,
  options: ExpressionOptions,
  previewActions?: Record<string, number>,
): ExpressionOptions {
  const merged: Record<string, number> = {
    ...source?.face.actions,
    ...source?.face.extras,
    ...options.adjustments,
  };
  const strength = options.strength > 0.05 ? options.strength : 1;
  const usePreview = !!previewActions && options.strength > 0.05;
  const readEffective = (key: string): number =>
    usePreview && key in previewActions! ? clamp01((previewActions![key] ?? 0) / strength) : clamp01(merged[key] ?? 0);
  let blink = clamp01((readEffective('eyeBlinkLeft') + readEffective('eyeBlinkRight')) / 2);
  let squint = clamp01((readEffective('eyeSquintLeft') + readEffective('eyeSquintRight')) / 2);
  let wide = clamp01((readEffective('eyeWideLeft') + readEffective('eyeWideRight')) / 2);
  if (blink > 0.2) {
    wide *= Math.max(0, 1 - 1.4 * blink);
    squint *= Math.max(0.35, 1 - 0.55 * Math.min(1, blink));
  }
  const opposing = Math.min(squint, wide);
  squint = clamp01(squint - opposing);
  wide = clamp01(wide - opposing);
  const adjustments = {
    ...options.adjustments,
    eyeBlinkLeft: blink,
    eyeBlinkRight: blink,
    eyeSquintLeft: squint,
    eyeSquintRight: squint,
    eyeWideLeft: wide,
    eyeWideRight: wide,
  };
  return {
    ...options,
    adjustments,
    regions: { ...options.regions, eyes: true },
    neutralRegions: options.neutralRegions?.filter(r => r !== 'eyes'),
  };
}
