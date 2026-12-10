import { openSubscription } from '@circular/client/subscription';
import { pipelineRootsSubscription } from '@circular/client';
import { fault, hex } from './query.mjs';
import { inSpace, readFailureCode } from './reasons.mjs';
import { openRecords } from './session.mjs';

export async function closed(subscription) {
  const answer = await subscription.close();
  if (answer !== null) accepted(answer);
}

export function accepted(ack, credit = false) {
  if (credit ? Array.isArray(ack) && ack[0] === 1n : ack === 1n) return;
  throw fault(ack?.[0] === 2n ? inSpace('Subscription', ack[1].code) : 'SUBSCRIPTION_ANSWER_UNEXPECTED');
}
export async function credited(subscription, frames) {
  const ack = await subscription.credit(frames);
  if (ack !== null) accepted(ack, true);
}

export const rootSite = row => row.project === null ? row.site : hex(row.project);

export function followRoots(daemon, show) {
  let subscription, left = false;
  const { promise: opened, resolve } = Promise.withResolvers();
  void (async () => {
    try {
      subscription = await openSubscription(daemon, { target: pipelineRootsSubscription.name, args: null, initialCredit: 1n });
      resolve();
      accepted(subscription.ack);
      const rows = new Map();
      let complete = false;
      while (!left) {
        const frame = await subscription.receive(Infinity);
        if (left) break;
        if (frame === null) throw { code: inSpace('Subscription', subscription.ended?.code) };
        if (frame.arm === 'RetentionComplete') complete = true;
        else rows.set(rootSite(frame.payload), frame.payload);
        if (complete) show({ items: [...rows.values()] });
        if (!left) await credited(subscription, 1n);
      }
    } catch (error) {
      if (!left) show({ code: readFailureCode(error) });
    } finally {
      resolve();
      if (!subscription?.ended) subscription?.release();
    }
  })();
  return { opened, leave() { left = true; subscription?.release(); } };
}

export function followRecords(session, scope, onRecord, onStatus, onObserving, { target, credit = 1n, liveOnly = false, lens, live, onWallClock } = {}) {
  let stopping = false, observing = false;
  const done = (async () => {
    let subscription, opened = false, ended = false, faulted = false, pass, failure, terminal, why, draining = false, past = false;
    let woken = [];
    const drain = async () => {
      draining = true;
      try {
        while (woken.length && !stopping) {
          const batch = woken;
          woken = [];
          await onRecord(batch);
        }
      } finally { draining = false; }
    };
    const start = () => { if (!draining) pass = drain().catch(error => { failure = error; }); };
    try {
      subscription = await openRecords(session, scope, credit, target, lens, live);
      accepted(subscription.ack);
      opened = true; observing = !stopping;
      if (observing) onObserving?.();
      let sweeping = false, swept = 0n;
      while (!stopping && !ended) {
        const result = { frame: await subscription.receive(...(sweeping ? [0] : [])), ended: subscription.ended };
        if (result.ended) {
          ended = true; observing = false; terminal = inSpace('Subscription', result.ended.code); why = result.ended.reason;
          break;
        }
        if (!result.frame) {
          if (sweeping) {
            sweeping = false;
            const taken = swept; swept = 0n;
            if (!stopping) await credited(subscription, taken);
            start();
          }
          continue;
        }
        if (result.frame.arm === 'RetentionComplete') {
          past = true;
          if (!stopping) await credited(subscription, 1n);
          continue;
        }
        if (stopping) break;
        if (result.frame.payload.wallClock) onWallClock?.(result.frame.payload.wallClock);
        const held = liveOnly && result.frame.origin === 'Retained' && !past;
        if (!held) woken.push(result.frame.payload);
        if (failure) throw failure;
        if (credit > 1n) { swept += 1n; sweeping = true; continue; }
        if (!stopping) await credited(subscription, 1n);
        if (!held) start();
      }
      await pass;
      if (!stopping && woken.length) { start(); await pass; }
      if (failure) throw failure;
      if (terminal !== undefined && !stopping) onStatus(terminal, 'SubscriptionEnded', why);
    } catch (error) {
      observing = false; faulted = true;
      if (!stopping && !ended) onStatus(readFailureCode(error));
    } finally {
      observing = false;
      try { await pass; } catch {   }
      if (subscription !== undefined) {
        try {
          if (opened && !ended && !faulted) await closed(subscription);
        } catch (error) { if (!stopping) onStatus(readFailureCode(error)); }
        finally { subscription.release(); }
      }
    }
  })();
  return { done, get observing() { return observing; }, stop() { stopping = true; observing = false; return done; } };
}
