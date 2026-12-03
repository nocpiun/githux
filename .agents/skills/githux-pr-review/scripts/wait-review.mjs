#!/usr/bin/env node
import { setTimeout as delay } from 'node:timers/promises';
import { mkdir, writeFile, rename, unlink } from 'node:fs/promises';
import { dirname, resolve, sep } from 'node:path';
import { pathToFileURL } from 'node:url';
import { randomUUID } from 'node:crypto';

import { ghApi, createGithubApi } from './github-api.mjs';
import { inspectReview, event, PROVAL } from './review-state.mjs';
export { ghApi, createGithubApi, inspectReview };
const SHA = /^[0-9a-f]{40}$/i;
const ISO = /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d)$/;
const codes = { review_arrived: 0, review_completed: 0, checks_ready: 0, error: 1, timeout: 2, head_changed: 3,
  pr_closed: 4, unverified_bot_message: 5, ci_failed: 6, merge_conflict: 8, history_pending: 10, evidence_incomplete: 11,
  base_changed: 13, ci_unverified: 14, merge_blocked: 15, trigger_changed: 16, interrupted: 130 };
export const HELP = [
  '通过 gh CLI 只读等待 Proval 审查与 CI。',
  'node wait-review.mjs --repo OWNER/REPO --pr N --head 完整40位SHA',
  '  [--since ISO时间] [--after-review-id N] [--after-comment-id N]',
  '  [--reviewer LOGIN ...] [--interval-seconds 30] [--timeout-seconds 3600]',
  '  [--wait-ci true|false] [--check NAME ...] [--evidence-grace-seconds 120]',
  '  [--clean-summary-digest SHA256] [--out 文件]',
  'timeout=0 只读查询一次；默认等待1小时。默认作者：' + PROVAL.login,
  '退出码：0 审查证据到达；1 错误；2 超时；3 head改变；4 PR关闭；',
  '5 Bot正文需核实；6 CI失败；8 合并冲突；10 历史或人工线程待处理；',
  '11 证据缺失；13 基线变化；14 CI待核实；',
  '15 合并阻塞；16 发现手动请求；130 中断。退出0不等于允许合并。',
].join('\n');

export function parseArgs(argv) {
  if (argv.length === 1 && argv[0] === '--help') return { help: true };
  const values = {};
  const allowed = new Set(['repo', 'pr', 'head', 'since', 'after-review-id',
    'after-comment-id', 'reviewer', 'interval-seconds', 'timeout-seconds', 'out', 'wait-ci', 'check', 'auto-retry', 'retry-state',
    'evidence-grace-seconds', 'clean-summary-digest']);
  for (let i = 0; i < argv.length; i += 2) {
    const key = argv[i].replace(/^--/, '');
    const value = argv[i + 1];
    if (!argv[i].startsWith('--') || !allowed.has(key) || !value || value.startsWith('--'))
      throw new Error('无效参数：' + argv[i]);
    if (key === 'reviewer' || key === 'check') (values[key] ??= []).push(value);
    else {
      if (Object.hasOwn(values, key)) throw new Error('重复参数：' + key);
      values[key] = value;
    }
  }
  if (!/^[A-Za-z0-9][A-Za-z0-9-]*\/[A-Za-z0-9_.-]+$/.test(values.repo ?? '') ||
      ['.', '..'].includes(values.repo?.split('/')[1])) throw new Error('需要 OWNER/REPO');
  if (!SHA.test(values.head ?? '')) throw new Error('需要完整40位 head SHA');
  const number = (key, fallback, min, max = Number.MAX_SAFE_INTEGER) => {
    const raw = values[key] ?? String(fallback);
    if (!/^\d+$/.test(raw) || !Number.isSafeInteger(Number(raw)) ||
        Number(raw) < min || Number(raw) > max) throw new Error('无效数值：' + key);
    return Number(raw);
  };
  if (values.since && (!ISO.test(values.since) || !Number.isFinite(Date.parse(values.since))))
    throw new Error('since 必须是带时区的 ISO 时间');
  const reviewers = values.reviewer ?? [PROVAL.login];
  if (reviewers.some(v => !/^[A-Za-z0-9][A-Za-z0-9-]*(?:\[bot\])?$/.test(v)))
    throw new Error('无效 reviewer login');
  if (number('after-comment-id', 0, 0) && !values.since)
    throw new Error('--after-comment-id requires --since from the trigger comment');
  if (values['wait-ci'] !== undefined && !['true', 'false'].includes(values['wait-ci']))
    throw new Error('wait-ci must be true or false');
  if (values.check && values['wait-ci'] !== 'true') throw new Error('--check requires --wait-ci true');
  if (values['auto-retry'] !== undefined && values['auto-retry'] !== 'false')
    throw new Error('Review polling is read-only. See the skill for manual retriggers.');
  if (values['retry-state'] !== undefined) throw new Error('--retry-state is retired');
  if (values['clean-summary-digest'] && !/^[0-9a-f]{64}$/i.test(values['clean-summary-digest']))
    throw new Error('--clean-summary-digest requires the SHA256 from review.summary.digest');
  return {
    cleanSummaryDigest: values['clean-summary-digest']?.toLowerCase(),
    waitCi: values['wait-ci'] === 'true', checks: [...new Set(['CI', ...(values.check ?? [])])],
    repo: values.repo, pr: number('pr', undefined, 1), head: values.head.toLowerCase(),
    since: values.since, afterReviewId: number('after-review-id', 0, 0),
    afterCommentId: number('after-comment-id', 0, 0), reviewers,
    intervalMs: number('interval-seconds', 30, 1, 3600) * 1000,
    timeoutMs: number('timeout-seconds', 3600, 0, 86400) * 1000, out: values.out,
    evidenceGraceMs: number('evidence-grace-seconds', 120, 0, 300) * 1000,
  };
}

export async function waitForReview(options, {
  api = ghApi, now = Date.now, sleep = (ms, signal) => delay(ms, undefined, { signal }),
  signal, progress = () => {},
} = {}) {
  const current = { ...options }, deadline = now() + options.timeoutMs;
  let errors = 0, attempts = 0, lastError, lastProgress = '', pending, lastObservation, partialObservation;
  let nextQueryAt = 0, evidenceDeadline;
  const softStates = new Set(['evidence_incomplete', 'ci_unverified']);
  const finish = (status, extra = {}) => event(current, status, {
    ...pending, status, attempts, last_error: lastError ?? null,
    ...(lastError && lastObservation ? { last_observation: lastObservation } : {}),
    ...(partialObservation ? { partial_observation: partialObservation } : {}), ...extra,
  });

  const query = async budget => {
    const request = new AbortController();
    const forwardAbort = () => request.abort(signal.reason);
    signal?.addEventListener('abort', forwardAbort, { once: true });
    const timer = setTimeout(() => request.abort(), budget);
    pending = undefined;
    partialObservation = undefined;
    try {
      const found = await inspectReview(current, api, request.signal, value => {
        pending = value;
        lastObservation = { ...value, observed_at: new Date(now()).toISOString() };
        current.expectedBase ??= value.integration?.base_sha;
      });
      errors = 0; lastError = undefined; nextQueryAt = 0;
      if (found && softStates.has(found.status) && options.timeoutMs > 0 && options.evidenceGraceMs > 0) {
        evidenceDeadline ??= now() + options.evidenceGraceMs;
        return now() >= evidenceDeadline ? { ...found, propagation_grace_expired: true } : null;
      }
      evidenceDeadline = undefined;
      return found;
    } catch (error) {
      if (signal?.aborted || (!request.signal.aborted && !error.transient)) throw error;
      errors++;
      lastError = request.signal.aborted ? '查询达到等待时限' : error.message;
      nextQueryAt = Math.max(nextQueryAt, error.retryAt || 0);
      partialObservation = error.snapshot;
      pending = { waiting_on: 'api' };
      return null;
    } finally {
      clearTimeout(timer);
      signal?.removeEventListener('abort', forwardAbort);
    }
  };
  try {
    for (;;) {
      signal?.throwIfAborted();
      if (attempts && now() >= deadline) return finish('timeout');
      attempts++;
      const found = await query(options.timeoutMs === 0 ? 50000 : Math.max(1, deadline - now()));
      if (found) return finish(found.status, found);
      if (!options.timeoutMs) return finish('timeout');
      const phase = [pending?.review?.state ?? 'unknown', pending?.threads?.state ?? 'unknown', pending?.ci?.state ?? 'unknown'];
      const blocker = pending?.integration?.blockers?.includes('blocked_label') ? '；合并受 blocked 标签限制' : '';
      const message = lastError ? '查询退避：' + lastError : '等待：审查=' + phase[0] + '；线程=' + phase[1] + '；CI=' + phase[2] + blocker;
      if (message !== lastProgress) { progress(message); lastProgress = message; }
      const interval = errors ? Math.max(options.intervalMs, Math.min(120000, options.intervalMs * 2 ** Math.min(errors, 3))) : options.intervalMs;
      const time = now();
      const untilEvidence = !errors && evidenceDeadline !== undefined ? evidenceDeadline - time : Infinity;
      const wait = Math.max(0, Math.min(interval, untilEvidence), nextQueryAt - time);
      await sleep(Math.min(wait, Math.max(0, deadline - time)), signal);
    }
  } catch (error) {
    error.snapshot ??= partialObservation;
    error.lastObservation = lastObservation;
    throw error;
  }
}

function pathKey(value) {
  const absolute = resolve(value);
  return process.platform === 'win32' ? absolute.toLowerCase() : absolute;
}
export async function saveResult(file, value) {
  const target = resolve(file);
  await mkdir(dirname(target), { recursive: true });
  const temporary = target + '.' + randomUUID() + '.tmp';
  try {
    await writeFile(temporary, JSON.stringify(value, null, 2) + '\n', { encoding: 'utf8', flag: 'wx' });
    await rename(temporary, target);
  } finally { await unlink(temporary).catch(error => { if (error.code !== 'ENOENT') throw error; }); }
}

function outputPath(argv) {
  const value = name => {
    const indexes = argv.flatMap((v, i) => v === name ? [i] : []);
    return indexes.length === 1 && argv[indexes[0] + 1] && !argv[indexes[0] + 1].startsWith('--') ? argv[indexes[0] + 1] : null;
  };
  const out = value('--out');
  if (!out) return null;
  const retry = value('--retry-state');
  const oldJournal = resolve('.agents/task/review-retries');
  const destination = pathKey(out);
  if ((retry && destination === pathKey(retry)) || destination.startsWith(pathKey(oldJournal) + sep))
    throw new Error('--out must not overwrite a retired retry journal');
  return out;
}

export async function main(argv = process.argv.slice(2), { wait = waitForReview, signal } = {}) {
  const control = new AbortController();
  const stop = () => control.abort();
  process.once('SIGINT', stop); process.once('SIGTERM', stop);
  signal?.addEventListener('abort', stop, { once: true });
  if (signal?.aborted) stop();
  const identity = { schema_version: 4, run_id: randomUUID(), started_at: new Date().toISOString(),
    review_passed: null, verdict: 'not_evaluated' };
  let out, options;
  const complete = async result => {
    const final = { ...identity, ...result, finished_at: new Date().toISOString() };
    if (out) {
      try { await saveResult(out, final); }
      catch (error) { final.output_error = error.message; final.status = 'error'; }
    }
    process.stdout.write(JSON.stringify(final, null, 2) + '\n');
    return codes[final.status] ?? 1;
  };
  try {
    out = outputPath(argv);
    options = parseArgs(argv);
    if (options.help) { process.stdout.write(HELP + '\n'); return 0; }
    // Invalidate previous success before the first network request.
    if (out) await saveResult(out, { ...identity, repo: options.repo, pr: options.pr, head: options.head, status: 'running' });
    const result = await wait(options, { signal: control.signal, progress: text => process.stderr.write(text + '\n') });
    return await complete(result);
  } catch (error) {
    return await complete({ ...(error.snapshot ? { partial_observation: error.snapshot, waiting_on: 'api' } : {}),
      ...(error.lastObservation ? { last_observation: error.lastObservation } : {}),
      status: control.signal.aborted ? 'interrupted' : 'error',
      repo: options?.repo, pr: options?.pr, head: options?.head, message: error.message });
  } finally {
    process.removeListener('SIGINT', stop); process.removeListener('SIGTERM', stop);
    signal?.removeEventListener('abort', stop);
  }
}
if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href)
  process.exitCode = await main();
