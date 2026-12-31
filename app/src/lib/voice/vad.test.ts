import { describe, expect, it } from 'vitest';
import { ECHO_TAIL, FRAME_MS, Vad } from './vad';

const feed = (v: Vad, level: number, ms: number) => {
  const out: (string | null)[] = [];
  for (let i = 0; i < ms / FRAME_MS; i++) out.push(v.push(level));
  return out.filter(Boolean);
};

describe('Vad', () => {
  it('stays silent on a quiet room', () => {
    const v = new Vad();
    expect(feed(v, 0.003, 5000)).toEqual([]);
    expect(v.speaking).toBe(false);
  });

  it('starts after a sustained burst and ends after the pause', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    expect(feed(v, 0.1, 400)).toEqual(['pre', 'start']);
    expect(v.speaking).toBe(true);
    expect(feed(v, 0.002, 600)).toEqual([]);
    expect(feed(v, 0.002, 400)).toEqual(['end']);
    expect(v.speaking).toBe(false);
  });

  it('ignores a click shorter than the start window', () => {
    const v = new Vad();
    feed(v, 0.003, 300);
    expect(feed(v, 0.2, 60)).toEqual([]);
    expect(feed(v, 0.003, 300)).toEqual([]);
  });

  it('keeps the turn open across short pauses', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    feed(v, 0.1, 400);
    expect(feed(v, 0.002, 500)).toEqual([]);
    feed(v, 0.1, 200);
    expect(feed(v, 0.002, 500)).toEqual([]);
    expect(v.speaking).toBe(true);
  });

  it('adapts its threshold to a noisy room', () => {
    const v = new Vad();
    feed(v, 0.02, 3000);
    expect(feed(v, 0.03, 600)).toEqual([]);
    expect(feed(v, 0.2, 400)).toEqual(['pre', 'start']);
  });

  it('needs louder and longer speech while the assistant talks', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    expect(feed(v, 0.03, 600)).toEqual([]);
    expect(feed(v, 0.2, 200)).toEqual([]);
    expect(feed(v, 0.2, 200)).toEqual(['start']);
  });

  it('honours a configured pause length and reset', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setHang(300);
    feed(v, 0.1, 400);
    expect(feed(v, 0.002, 400)).toEqual(['end']);
    feed(v, 0.1, 400);
    v.reset();
    expect(v.speaking).toBe(false);
  });

  it('does not mistake the assistant playback for the user, however long it plays', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    let events = 0;
    for (let i = 0; i < 3000; i++) if (v.push(0.04 + 0.03 * Math.abs(Math.sin(i / 7)))) events++;
    expect(events).toBe(0);
    expect(v.echoLevel).toBeGreaterThan(0.05);
  });

  it('still lets a clearly louder user barge in over the playback level', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    for (let i = 0; i < 500; i++) v.push(0.05);
    expect(feed(v, 0.3, 400)).toEqual(['start']);
  });

  it('measures the playback from the moment the speech engine really starts, however late that is', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    feed(v, 0.003, 3000);
    v.anchorEcho();
    let events = 0;
    for (let i = 0; i < 600; i++) if (v.push(0.04 + 0.03 * Math.abs(Math.sin(i / 7)))) events++;
    expect(events).toBe(0);
    expect(v.echoLevel).toBeGreaterThan(0.05);
  });

  describe('in the first reply of a conversation', () => {
    const start = (before = 0.003) => {
      const v = new Vad();
      feed(v, 0.003, 500);
      v.setStrict(true);
      const early = feed(v, before, 400);
      v.anchorEcho();
      return { v, early };
    };

    it.each([0.025, 0.05, 0.12])('hears a voice at %d that comes once the speakers would have been heard', (level) => {
      for (const ms of [1320, 1360, 1400]) {
        const { v } = start();
        expect(feed(v, 0.003, ms)).toEqual([]);
        expect(feed(v, level, 400)).toEqual(['start']);
      }
    });

    it('hears a voice that was there before the reply started', () => {
      const { v, early } = start(0.03);
      expect(early).toEqual([]);
      expect(feed(v, 0.03, 400)).toEqual(['start']);
    });

    it('does not take a noisy room for a voice that was there before', () => {
      const v = new Vad();
      feed(v, 0.02, 4000);
      v.setStrict(true);
      feed(v, 0.02, 600);
      v.anchorEcho();
      expect(feed(v, 0.02, 300)).toEqual([]);
      expect(feed(v, 0.11, 8000)).toEqual([]);
    });

    it.each([0, 100, 300, 700, 900])('does not take the speakers for the user when they are heard %d ms after the engine starts', (ms) => {
      const { v } = start();
      feed(v, 0.003, ms);
      let events = 0;
      for (let i = 0; i < 600; i++) if (v.push(0.04 + 0.03 * Math.abs(Math.sin(i / 7)))) events++;
      expect(events).toBe(0);
    });
  });

  describe('a voice over the reply', () => {
    const syllables = (v: Vad, level: number, n: number) => Array.from({ length: n }, () => [...feed(v, level, 120), ...feed(v, level / 2, 60), ...feed(v, level / 12, 60)]).flat();
    const speakers = (v: Vad, ms: number) => {
      const out: (string | null)[] = [];
      for (let i = 0; i < ms / FRAME_MS; i++) out.push(v.push(0.01 + 0.02 * Math.abs(Math.sin(i / 5))));
      return out.filter(Boolean);
    };
    const talking = (play: (v: Vad) => void) => {
      const v = new Vad();
      feed(v, 0.003, 500);
      v.setStrict(true);
      v.anchorEcho();
      play(v);
      return v;
    };

    it('is heard through its pauses between syllables', () => {
      expect(syllables(talking((v) => speakers(v, 4000)), 0.15, 4)).toEqual(['start']);
    });

    it('is not taken for the echo when it gets louder little by little', () => {
      const v = talking((v) => speakers(v, 4000));
      feed(v, 0.05, 60);
      feed(v, 0.08, 60);
      feed(v, 0.11, 60);
      expect(syllables(v, 0.15, 5)).toEqual(['start']);
    });

    it('is heard at a low level when the speakers are not', () => {
      expect(syllables(talking((v) => feed(v, 0.002, 4000)), 0.03, 5)).toEqual(['start']);
    });

    it('is not made of the reply alone, or of coughs far apart', () => {
      expect(speakers(talking((v) => speakers(v, 1500)), 30_000)).toEqual([]);
      const v = talking((v) => feed(v, 0.002, 4000));
      expect(Array.from({ length: 10 }, () => [...feed(v, 0.12, 160), ...feed(v, 0.002, 600)]).flat()).toEqual([]);
    });
  });

  it('does not take the syllables of the first reply for a voice while it learns how loud they are', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    v.anchorEcho();
    feed(v, 0.003, 400);
    expect(Array.from({ length: 12 }, () => [...feed(v, 0.05, 160), ...feed(v, 0.02, 80)]).flat()).toEqual([]);
  });

  it('does not take speakers it hardly hears at first for headphones', () => {
    const v = new Vad();
    feed(v, 0.002, 500);
    v.setStrict(true);
    v.anchorEcho();
    const reply = Array.from({ length: 8 }, () => [...feed(v, 0.011, 120), ...feed(v, 0.002, 80)]);
    expect([...reply, ...Array.from({ length: 8 }, () => [...feed(v, 0.016, 160), ...feed(v, 0.008, 80)])].flat()).toEqual([]);
  });

  it('starts from what the last reply sounded like before a reload', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    feed(v, 0.003, 5000);
    v.setStrict(false);
    v.reset(true);
    const next = new Vad();
    next.heardBack = JSON.parse(JSON.stringify(v.heardBack));
    feed(next, 0.003, 500);
    next.setStrict(true);
    next.anchorEcho();
    expect(feed(next, 0.03, 400)).toEqual(['start']);
  });

  it('takes a playback that starts late for the user when the start was not announced', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    feed(v, 0.003, 3000);
    expect(feed(v, 0.07, 600)).toContain('start');
  });

  it('ignores an echo anchor when not speaking', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.anchorEcho();
    expect(feed(v, 0.1, 400)).toEqual(['pre', 'start']);
  });

  it('keeps discounting the playback that is still sounding after the engine says it ended', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    feed(v, 0.06, 1000);
    v.setStrict(false);
    expect(feed(v, 0.06, 500)).toEqual([]);
  });

  it('hears a clearly louder user inside the tail', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    feed(v, 0.06, 1000);
    v.setStrict(false);
    expect(feed(v, 0.4, 500)).toContain('start');
  });

  it('hears a user who answers at a similar level right after the reply', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    feed(v, 0.05, 1500);
    v.setStrict(false);
    expect(feed(v, 0.12, 600)).toContain('start');
  });

  it('does not re-arm the tail when strict is released twice', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    feed(v, 0.05, 1500);
    v.setStrict(false);
    feed(v, 0.05, 400);
    v.setStrict(false);
    feed(v, 0.003, (ECHO_TAIL + 5) * FRAME_MS);
    expect(feed(v, 0.1, 400)).toContain('start');
  });

  it('starts the next session non-strict after a recalibrating reset during the tail', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    feed(v, 0.05, 1500);
    v.setStrict(false);
    v.reset(true);
    feed(v, 0.003, 600);
    expect(feed(v, 0.1, 300)).toContain('start');
  });

  it('listens normally again once the tail has passed', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    feed(v, 0.06, 1000);
    v.setStrict(false);
    feed(v, 0.003, (ECHO_TAIL + 5) * FRAME_MS);
    expect(feed(v, 0.1, 400)).toContain('start');
  });

  it('does not delay a user who is already speaking when the playback ends', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    feed(v, 0.06, 1000);
    feed(v, 0.4, 500);
    expect(v.speaking).toBe(true);
    v.setStrict(false);
    expect(v.echoLevel).toBe(0);
  });

  it('forgets the playback level when the assistant stops talking', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    feed(v, 0.06, 400);
    v.setStrict(false);
    feed(v, 0.003, ECHO_TAIL * FRAME_MS + 200);
    expect(v.echoLevel).toBe(0);
    feed(v, 0.003, 300);
    expect(feed(v, 0.1, 300)).toContain('start');
  });

  it('warns early after two loud frames and drops it when the burst was only a click', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    expect(feed(v, 0.2, 40)).toEqual(['pre']);
    expect(feed(v, 0.003, 40)).toEqual(['drop']);
    expect(feed(v, 0.2, 400)).toEqual(['pre', 'start']);
  });

  it('lets the user barge in after a few seconds of playback even when they started loud', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    feed(v, 0.03, 6000);
    feed(v, 0.2, 200);
    feed(v, 0.02, 20);
    expect(feed(v, 0.2, 8000)).toEqual(['start']);
  });

  it('still blocks playback whose audio begins late after speech was requested', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    feed(v, 0.003, 600);
    expect(feed(v, 0.05, 12000)).toEqual([]);
  });
  it('takes the pauses of a long talk for the background, so the next words are heard at once', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    for (let i = 0; i < 10; i++) {
      feed(v, 0.1, 600);
      feed(v, 0.01, 200);
    }
    v.relearn();
    expect(v.speaking).toBe(false);
    expect(v.noiseFloor).toBeLessThan(0.03);
    expect(feed(v, 0.1, 140)).toContain('start');
  });

  it('stops taking a steady noise for speech once it is learnt', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    expect(feed(v, 0.05, 5000)).toContain('start');
    v.relearn();
    expect(v.noiseFloor).toBeCloseTo(0.05, 2);
    expect(feed(v, 0.05, 20_000)).toEqual([]);
    expect(feed(v, 0.3, 200)).toContain('start');
  });

  describe('once a reply was not heard back', () => {
    const reply = (v: Vad, play: () => void) => {
      v.setStrict(true);
      play();
      v.setStrict(false);
      feed(v, 0.003, 3000);
    };
    const after = (play: (v: Vad) => void) => {
      const v = new Vad();
      feed(v, 0.003, 500);
      reply(v, () => play(v));
      return v;
    };
    const headphones = (v: Vad) => feed(v, 0.003, 5000);

    it.each([0, 300, 1000])('hears a user in headphones who starts %d ms into the next one', (ms) => {
      const v = after(headphones);
      v.setStrict(true);
      feed(v, 0.003, ms);
      expect(feed(v, 0.1, 400)).toEqual(['start']);
    });

    it('hears a short answer right after a reply', () => {
      const v = after(headphones);
      v.setStrict(true);
      feed(v, 0.003, 3000);
      v.setStrict(false);
      feed(v, 0.003, 100);
      expect(feed(v, 0.1, 260)).toContain('start');
    });

    it('is not made deaf by a cough or a short word during a reply', () => {
      const v = after((x) => (feed(x, 0.003, 2000), feed(x, 0.12, 100), feed(x, 0.003, 3000)));
      v.setStrict(true);
      feed(v, 0.003, 300);
      expect(feed(v, 0.12, 400)).toEqual(['start']);
    });

    it('does not let a short reply with one short sound hide the start of the next answer', () => {
      const v = after((x) => (feed(x, 0.003, 300), feed(x, 0.12, 200), feed(x, 0.003, 200)));
      v.setStrict(true);
      feed(v, 0.003, 300);
      expect(feed(v, 0.12, 400)).toEqual(['start']);
    });

    it('is not fooled by an echo that only comes in bursts', () => {
      const bursts = (v: Vad) => Array.from({ length: 5 }, () => [...feed(v, 0.006, 1700), ...feed(v, 0.05, 300)]).flat();
      const v = after(bursts);
      const cuts: number[] = [];
      for (let i = 0; i < 6; i++) reply(v, () => cuts.push(bursts(v).filter((e) => e === 'start').length));
      expect(Math.max(...cuts.slice(1))).toBeLessThanOrEqual(cuts[0]);
    });

    it('lets one reply be cut when speakers replace the headphones, not the next ones', () => {
      const v = after(headphones);
      let cuts = 0;
      for (let i = 0; i < 6; i++) reply(v, () => (cuts += feed(v, 0.06, 6000).filter((e) => e === 'start').length));
      expect(cuts).toBe(1);
    });

    it('expects the speakers to be as loud as in the last reply, so its start does not cut the next one', () => {
      const start = (v: Vad) => [...feed(v, 0.003, 420), ...feed(v, 0.021, 200), ...feed(v, 0.06, 5000)];
      let first: unknown[] = [];
      const v = after((x) => (first = start(x)));
      expect(first).toContain('start');
      v.setStrict(true);
      expect(start(v)).toEqual([]);
    });

    it('goes back to hearing a voice after the first moments even when the last reply held that voice', () => {
      const v = after((x) => (feed(x, 0.02, 2000), feed(x, 0.12, 300), feed(x, 0.02, 3000)));
      v.setStrict(true);
      feed(v, 0.02, 1500);
      expect(feed(v, 0.12, 400)).toEqual(['start']);
    });

    it('goes on hearing a user who interrupts every reply', () => {
      const v = after(headphones);
      for (let i = 0; i < 4; i++)
        reply(v, () => {
          expect(feed(v, 0.1, 1000)).toEqual(['start']);
          v.wasUser();
        });
    });
  });

  it('hears a louder voice late in a long reply from the speakers', () => {
    const v = new Vad();
    feed(v, 0.003, 500);
    v.setStrict(true);
    feed(v, 0.06, 20_000);
    expect(feed(v, 0.2, 400)).toEqual(['start']);
  });
});
