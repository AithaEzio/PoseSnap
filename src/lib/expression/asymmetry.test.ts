import { describe, expect, it } from 'vitest';
import { adjustDetailWithMirror, bilateralDeltas, equalizeEyeAsymmetry, mirrorDetailId } from './asymmetry';
import { defaultOptions, type ExpressionSource } from './types';

function mockSource(actions: Record<string, number>): ExpressionSource {
  return {
    version: 1,
    kind: 'photo',
    imageId: 'img-1',
    face: { id: 1, box: [0, 0, 100, 100], score: 0.99, actions, extras: {} },
    unknown: [],
    warnings: [],
    created: 0,
  } as unknown as ExpressionSource;
}

describe('expression asymmetry & mirror lock', () => {
  it('computes L/R deltas and flags significant asymmetry', () => {
    const src = mockSource({ eyeBlinkLeft: 0.8, eyeBlinkRight: 0.1, mouthSmileLeft: 0.5, mouthSmileRight: 0.5 });
    const deltas = bilateralDeltas(src, defaultOptions());
    const blink = deltas.find(d => d.id === 'eyeBlink')!;
    const smile = deltas.find(d => d.id === 'mouthSmile')!;
    expect(blink.delta).toBeCloseTo(0.7, 5);
    expect(blink.asymmetric).toBe(true);
    expect(smile.delta).toBeCloseTo(0, 5);
    expect(smile.asymmetric).toBe(false);
  });

  it('mirrors eyelid edits when mirrorLock is enabled', () => {
    expect(mirrorDetailId('eyeBlinkLeft')).toBe('eyeBlinkRight');
    expect(mirrorDetailId('tongueOut')).toBeNull();
    const unlocked = adjustDetailWithMirror('eyeSquintLeft', 0.65, defaultOptions(), false);
    expect(unlocked.adjustments?.eyeSquintLeft).toBeCloseTo(0.65, 5);
    expect(unlocked.adjustments?.eyeSquintRight).toBeUndefined();

    const locked = adjustDetailWithMirror('eyeSquintLeft', 0.65, defaultOptions(), true);
    expect(locked.adjustments?.eyeSquintLeft).toBeCloseTo(0.65, 5);
    expect(locked.adjustments?.eyeSquintRight).toBeCloseTo(0.65, 5);
  });

  it('equalizes L/R eyelid pairs to their average and reconciles opposing squint/wide', () => {
    const src = mockSource({ eyeBlinkLeft: 0.8, eyeBlinkRight: 0.2, eyeSquintLeft: 0.3, eyeSquintRight: 0.1, eyeWideLeft: 0.0, eyeWideRight: 0.4 });
    const next = equalizeEyeAsymmetry(src, defaultOptions());
    expect(next.adjustments?.eyeBlinkLeft).toBeCloseTo(0.5, 5);
    expect(next.adjustments?.eyeBlinkRight).toBeCloseTo(0.5, 5);
    expect(next.adjustments?.eyeWideLeft).toBeCloseTo(0, 5);
    expect(next.adjustments?.eyeWideRight).toBeCloseTo(0, 5);
    expect(next.adjustments?.eyeSquintLeft).toBeCloseTo(next.adjustments?.eyeSquintRight ?? -1, 5);
  });

  it('prefers calibrated previewActions when equalizing eyes and computing deltas', () => {
    const src = mockSource({ eyeWideLeft: 0.05, eyeWideRight: 0.75 });
    const preview = { eyeWideLeft: 0.1, eyeWideRight: 0.5, eyeBlinkLeft: 0, eyeBlinkRight: 0, eyeSquintLeft: 0, eyeSquintRight: 0 };
    const deltas = bilateralDeltas(src, defaultOptions(), preview);
    expect(deltas.find(d => d.id === 'eyeWide')?.delta).toBeCloseTo(-0.4, 5);
    const next = equalizeEyeAsymmetry(src, defaultOptions(), preview);
    expect(next.adjustments?.eyeWideLeft).toBeCloseTo(0.3, 5);
    expect(next.adjustments?.eyeWideRight).toBeCloseTo(0.3, 5);
  });
});
