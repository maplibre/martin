import { describe, expect, it } from 'vitest';
import { acquireThumbSlot, MAX_CONCURRENT_THUMBS } from '@/components/catalogs/tiles';

describe('acquireThumbSlot', () => {
  it('limits concurrency, skips cancelled waiters and starts the next job on release', async () => {
    const held = await Promise.all(
      Array.from({ length: MAX_CONCURRENT_THUMBS }, () =>
        acquireThumbSlot(new AbortController().signal),
      ),
    );
    expect(held.every((release) => release !== null)).toBe(true);

    const cancelled = new AbortController();
    const cancelledSlot = acquireThumbSlot(cancelled.signal);
    const nextSlot = acquireThumbSlot(new AbortController().signal);
    let nextGranted = false;
    void nextSlot.then(() => {
      nextGranted = true;
    });

    cancelled.abort();
    expect(await cancelledSlot).toBeNull();
    await Promise.resolve();
    expect(nextGranted).toBe(false);

    held[0]?.();
    const nextRelease = await nextSlot;
    expect(nextRelease).not.toBeNull();

    nextRelease?.();
    for (const release of held.slice(1)) release?.();
  });
});
