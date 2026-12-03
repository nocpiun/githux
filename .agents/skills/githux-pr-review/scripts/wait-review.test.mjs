import test from 'node:test';
import { execFileSync } from 'node:child_process';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { parseArgs, inspectReview, waitForReview, saveResult, main, createGithubApi } from './wait-review.mjs';
import { inspectCI, checkoutRevision } from './ci-evidence.mjs';

const A = 'a'.repeat(40), B = 'b'.repeat(40), C = 'c'.repeat(40), M = 'd'.repeat(40);
const BOT = 'nocpiun-proval[bot]';
const since = '2026-10-25T10:00:00Z', stamp = '2026-10-25T10:00:10Z';
const args = ['--repo', 'acme/githux', '--pr', '42', '--head', A];
const options = extra => ({ ...parseArgs(args), ...extra });
const bot = { login: BOT, type: 'Bot', id: 364227731 };
const pr = extra => ({ state: 'open', labels: [], head: { sha: A, ref: 'chore/topic', repo: { full_name: 'acme/githux' } }, base: { ref: 'main', sha: B },
  created_at: since, mergeable: true, mergeable_state: 'clean', ...extra });
const activity = extra => ({ id: 72, after: A, ref: 'refs/heads/chore/topic', timestamp: since, activity_type: 'branch_creation', ...extra });
const review = extra => ({ id: 12, commit_id: A, submitted_at: stamp, user: bot, state: 'COMMENTED', body: '', ...extra });
const comment = extra => ({ id: 50, node_id: 'root50', user: bot, body: 'Finding', commit_id: A,
  pull_request_review_id: 12, created_at: stamp, ...extra });
const approval = extra => review({ state: 'APPROVED', ...extra });
const message = extra => ({ id: 30, user: bot, performed_via_github_app: { id: 6035246 }, created_at: stamp,
  body: 'Walked through the workflow and the checks for this change.', ...extra });
const summary = extra => message({ body: '## Overview\n\nThe waiter applies the owner’s review policy.\n\n## Main Issues\n\n' +
  'No new blocking findings in this push. I recommend merging once the current head meets the repository’s merge requirements.', ...extra });
const trigger = extra => ({ id: 99, user: { login: 'owner', type: 'User', id: 98 }, author_association: 'OWNER',
  created_at: stamp, body: '@nocpiun-proval', ...extra });
const run = extra => ({ id: 70, workflow_id: 44, check_suite_id: 55, run_number: 7, run_attempt: 1,
  repository: { full_name: 'acme/githux' }, path: '.github/workflows/ci.yml', event: 'pull_request',
  head_sha: A, status: 'completed', conclusion: 'success', html_url: 'https://example.test/run/70',
  pull_requests: [{ number: 42, head: { sha: A }, base: { ref: 'main', sha: B } }], ...extra });
const job = extra => ({ id: 91, name: 'CI', head_sha: A, run_id: 70, run_attempt: 1,
  status: 'completed', conclusion: 'success', check_run_url: 'https://api.github.com/repos/acme/githux/check-runs/91', ...extra });
const checkoutLog = sha => '2026-10-25T10:00:00Z [command]/usr/bin/git log -1 --format=%H\n2026-10-25T10:00:01Z ' + sha + '\n';
function fixture(settings = {}) {
  const calls = [];
  let headReads = 0, runReads = 0, baseReads = 0, activityReads = 0, commentReads = 0, reviewReads = 0;
  const api = async (path, config = {}) => {
    calls.push({ path, config });
    const s = typeof settings === 'function' ? settings() : settings;
    if (path.endsWith('/pulls/42')) return structuredClone((s.heads ?? [pr()])[Math.min(headReads++, (s.heads ?? [pr()]).length - 1)]);
    if (path.includes('/git/ref/heads/')) {
      const targets = s.targets ?? (s.heads ?? [pr()]).map(p => p.base.sha);
      return { ref: 'refs/heads/main', object: { type: 'commit', sha: targets[Math.min(baseReads++, targets.length - 1)] } };
    }
    if (path === 'repos/acme/githux/activity?ref=refs%2Fheads%2Fchore%2Ftopic&direction=desc&per_page=1') {
      const batches = s.activityReads ?? [s.activity ?? [activity()]];
      return structuredClone(batches[Math.min(activityReads++, batches.length - 1)]);
    }
    if (path.includes('/issues/42/comments')) {
      const batches = s.commentReads ?? [s.comments ?? []];
      return structuredClone(batches[Math.min(commentReads++, batches.length - 1)]);
    }
    if (path.includes('/pulls/42/reviews?')) {
      const batches = s.reviewReads ?? [s.reviews ?? []];
      return structuredClone(batches[Math.min(reviewReads++, batches.length - 1)]);
    }
    if (/\/reviews\/\d+\/comments/.test(path)) return structuredClone(s.reviewInline ?? s.inline ?? []);
    if (path.includes('/pulls/42/comments?')) return structuredClone(s.inline ?? []);
    if (path === 'graphql') {
      const pages = s.threadPages ?? [{ nodes: (s.inline ?? []).filter(c => !c.in_reply_to_id).map(c => ({
        id: 'thread' + c.id, isResolved: c.resolved ?? false, isOutdated: c.outdated ?? false,
        comments: { nodes: [{ id: c.node_id }] },
      })), pageInfo: { hasNextPage: false } }];
      const page = /after:"page(\d+)"/.exec(config.query)?.[1] ?? '0';
      return { data: { repository: { pullRequest: { reviewThreads: structuredClone(pages[Number(page)]) } } } };
    }
    if (path.endsWith('/actions/workflows/ci.yml')) return s.workflow ?? { id: 44, path: '.github/workflows/ci.yml' };
    if (path.includes('/actions/workflows/44/runs?')) {
      const groups = s.runPages ?? [s.runs ?? [run()]];
      return structuredClone(groups[Math.min(runReads++, groups.length - 1)]);
    }
    if (/\/actions\/runs\/\d+\/attempts\/\d+\/jobs/.test(path)) return structuredClone(s.jobs ?? [job()]);
    if (path.includes('/check-runs/')) {
      const id = Number(path.split('/').at(-1));
      const j = (s.jobs ?? [job()]).find(j => j.check_run_url?.endsWith('/' + id));
      return { id, name: j?.name, head_sha: A, app: { id: 15368 }, check_suite: { id: 55 },
        status: j?.status, conclusion: j?.conclusion, ...s.check };
    }
    if (path.endsWith('/logs')) return s.log ?? checkoutLog(M);
    if (path.includes('/commits/')) return s.commit ?? { sha: M, parents: [{ sha: B }, { sha: A }] };
    throw new Error('Unexpected request: ' + path);
  };
  return { api, calls };
}
async function harness(t, extra = {}) {
  const dir = await mkdtemp(join(tmpdir(), 'githux-review-flow-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  let clock = Date.parse(since);
  const sleeps = [], messages = [];
  const opts = options({ timeoutMs: 10000, intervalMs: 1000, evidenceGraceMs: 2000,
    ...extra });
  const deps = { now: () => clock, sleep: async ms => { sleeps.push(ms); clock += ms; }, progress: text => messages.push(text) };
  return { dir, opts, deps, sleeps, messages, now: () => clock };
}

// Identity and complete review batches.
test('arguments preserve required CI, validate boundaries and use one hour by default', () => {
  assert.equal(parseArgs(args).timeoutMs, 3600000);
  assert.equal(parseArgs(args).evidenceGraceMs, 120000);
  assert.deepEqual(parseArgs(args).reviewers, [BOT]);
  assert.doesNotThrow(() => parseArgs([...args, '--auto-retry', 'false']));
  assert.deepEqual(parseArgs([...args, '--wait-ci', 'true', '--check', 'Other']).checks, ['CI', 'Other']);
  for (const tail of [['--head', B], ['--foo', 'bar'], ['--timeout-seconds', '-1'], ['--interval-seconds', '0'],
    ['--since', 'tomorrow'], ['--reviewer', 'bot;evil'], ['--auto-retry', 'true'], ['--check', 'Other'],
    ['--evidence-grace-seconds', '301'], ['--after-comment-id', '30']]) assert.throws(() => parseArgs([...args, ...tail]));
  assert.equal(parseArgs([...args, '--timeout-seconds', '0']).timeoutMs, 0);
});

test('formal current-head approval is exposed without treating a submitted review as Proval run completion', async () => {
  const r = await inspectReview(options({ waitCi: true }), fixture({ reviews: [approval()] }).api);
  assert.equal(r.status, 'review_arrived');
  assert.equal(r.review.state, 'approved');
  assert.equal(r.review.latest[0].state, 'APPROVED');
  assert.equal(r.ci.state, 'success');
  assert.equal(r.review_passed, null);
  assert.equal(r.verdict, 'not_evaluated');
});

test('current approval plus unresolved old threads returns history work before pending CI', async () => {
  const old = comment({ commit_id: C, pull_request_review_id: 8, created_at: since, outdated: true });
  const reply = comment({ id: 51, node_id: 'reply51', in_reply_to_id: 50, user: { login: 'maintainer' }, body: 'Discuss this tradeoff' });
  const f = fixture({ reviews: [approval({ id: 13 })], inline: [old, reply], runs: [run({ status: 'in_progress' })] });
  const r = await inspectReview(options({ waitCi: true }), f.api);
  assert.equal(r.status, 'history_pending');
  assert.equal(r.review.state, 'approved');
  assert.equal(r.ci.state, 'pending');
  assert.equal(r.threads.current.length, 0);
  assert.equal(r.threads.historical[0].outdated, true);
  assert.equal(r.threads.historical[0].comments[1].user.login, 'maintainer');
  assert.ok(r.next_actions.includes('verify_historical_threads'));
  assert.ok(f.calls.every(c => !c.config.query || c.config.query.startsWith('query ')));
});

test('body-only feedback is delivered with concurrent CI failure', async () => {
  const r = await inspectReview(options({ waitCi: true }), fixture({
    reviews: [review({ body: 'The error path drops data' })], jobs: [job({ conclusion: 'failure' })],
    runs: [run({ conclusion: 'failure' })],
  }).api);
  assert.equal(r.status, 'review_arrived');
  assert.equal(r.review.reviews[0].comments.length, 0);
  assert.equal(r.ci.state, 'failed');
  assert.deepEqual(r.next_actions, ['assess_review', 'fix_ci']);
});

test('top-level Proval prose remains visible for triage even with a full SHA or an approval', async () => {
  for (const body of ['No findings on ' + A, 'The error path drops data', 'Can help with this PR']) {
    const r = await inspectReview(options({ since, waitCi: true }), fixture({ comments: [message({ body })], reviews: [approval()] }).api);
    assert.equal(r.status, 'unverified_bot_message');
    assert.equal(r.review.state, 'unverified');
    assert.equal(r.review.messages[0].body, body);
    assert.equal(r.review.latest[0].state, 'APPROVED');
    assert.equal(r.ci.state, 'success');
  }
});

test('old, pending, consumed, foreign-author and wrong-head reviews do not supply current evidence', async () => {
  const reviews = [approval({ state: 'PENDING' }), approval({ commit_id: B }), approval({ id: 2 }),
    approval({ submitted_at: since }), approval({ user: { login: 'human' } })];
  assert.equal(await inspectReview(options({ since: stamp, afterReviewId: 10 }), fixture({ reviews }).api), null);
});

test('former bot receipts and Proval lookalikes are ignored as review evidence', async () => {
  const former = { login: 'chatgpt-codex-connector[bot]', type: 'Bot' };
  const comments = [message({ user: former, performed_via_github_app: { id: 1144995 },
    body: '<!-- codex-review-receipt:v1 -->' }), message({ user: { ...bot, id: 11 } }),
    message({ user: { ...bot, type: 'User' } }), message({ performed_via_github_app: { id: 10 } }),
    message({ performed_via_github_app: undefined })];
  const reviews = [approval({ user: former }), approval({ user: { ...bot, login: 'nocpiun-prova1[bot]' } }),
    approval({ user: { ...bot, id: 11 } }), approval({ performed_via_github_app: { id: 10 } })];
  assert.equal(await inspectReview(options({ since }), fixture({ comments, reviews }).api), null);
});

test('latest submitted review supersedes older approval or requested changes for the same author', async () => {
  for (const [before, after, state] of [
    ['APPROVED', 'CHANGES_REQUESTED', 'feedback'], ['CHANGES_REQUESTED', 'APPROVED', 'approved'],
    ['APPROVED', 'DISMISSED', 'incomplete'], ['APPROVED', 'COMMENTED', 'incomplete'],
  ]) {
    const newer = review({ id: 14, state: after });
    const older = review({ id: 12, state: before });
    const r = await inspectReview(options(), fixture({ reviews: [newer, older] }).api);
    assert.equal(r.review.state, state);
    assert.equal(r.review.latest[0].id, 14);
    assert.deepEqual(r.review.reviews.map(item => item.id), [14, 12]);
  }
});

test('custom reviewers can still deliver current-commit formal feedback', async () => {
  const reviewer = 'custom-bot';
  const reviews = [review({ user: { login: reviewer }, body: 'Please fix the error path.' })];
  const r = await inspectReview(options({ reviewers: [reviewer] }), fixture({ reviews, comments: [message()] }).api);
  assert.equal(r.status, 'review_arrived');
  assert.equal(r.review.reviews[0].user.login, reviewer);
  assert.deepEqual(r.review.messages, []);
});

test('manual trigger advances the triage cursor without binding subsequent prose to the round', async () => {
  const old = message({ id: 22, created_at: since, updated_at: stamp });
  const after = message({ id: 100 });
  const r = await inspectReview(options({ since: stamp, afterCommentId: 99 }), fixture({ comments: [old, trigger(), after] }).api);
  assert.equal(r.status, 'unverified_bot_message');
  assert.deepEqual(r.review.messages.map(c => c.id), [100]);
  assert.deepEqual(r.review.historical_messages.map(c => c.id), [22]);
  assert.equal(r.newer_trigger, null);
});

test('without a push boundary, old prose and requests are retained for triage without ending a wait', async t => {
  const h = await harness(t, { timeoutMs: 0 });
  const comments = [message(), trigger()];
  const f = fixture({ comments, activity: [], reviews: [approval({ commit_id: B })] });
  const r = await waitForReview(h.opts, { ...h.deps, api: f.api });
  assert.equal(r.status, 'timeout');
  assert.equal(r.waiting_on, 'review');
  assert.equal(r.newer_trigger, null);
  assert.deepEqual(r.review.messages, []);
  assert.deepEqual(r.review.unscoped_messages.map(c => c.id), [30]);
  assert.equal(r.discussion[0].body, '@nocpiun-proval');
});

test('a GitHub push keeps earlier prose and requests from interrupting the next review without a cursor', async t => {
  const h = await harness(t);
  const api = fixture(() => ({ activity: [activity({ timestamp: stamp, activity_type: 'push' })],
    comments: h.now() === Date.parse(since) ? [message(), trigger()] :
      [message(), trigger(), message({ id: 100, created_at: '2026-10-25T10:00:11Z' })] })).api;
  const r = await waitForReview(h.opts, { ...h.deps, api });
  assert.deepEqual(h.sleeps, [1000]);
  assert.equal(r.status, 'unverified_bot_message');
  assert.deepEqual(r.review.messages.map(c => c.id), [100]);
  assert.deepEqual(r.review.historical_messages.map(c => c.id), [30]);
  assert.equal(r.newer_trigger, null);
});

test('a trusted GitHub summary passes after branch creation and PR open, independently of CI', async () => {
  const f = fixture({ comments: [summary()], runs: [run({ status: 'in_progress' })] });
  const first = await inspectReview(options(), f.api);
  assert.equal(first.status, 'review_completed');
  assert.equal(first.review_passed, true);
  assert.equal(first.verdict, 'no_blocking_findings');
  assert.equal(first.review.head_arrival.activity_type, 'branch_creation');
  assert.equal(first.review.summary.assessment, 'automatic');
  assert.equal(first.ci.state, 'not_requested');
  const restart = await inspectReview(options({ waitCi: true }), fixture({ comments: [summary()],
    activity: [activity({ id: 73, activity_type: 'push' })] }).api);
  assert.equal(restart.status, 'checks_ready');
  assert.equal(restart.review_passed, true);
  assert.equal(restart.ci.state, 'success');
});

test('stale, same-second, and unverifiable branch messages cannot pass even if edited later', async () => {
  for (const data of [
    { activity: [activity({ activity_type: 'force_push', timestamp: stamp })], comments: [summary({ updated_at: '2026-10-25T10:05:00Z' })] },
    { activity: [activity({ after: B })], comments: [summary()] },
    { activity: [activity({ ref: 'refs/heads/another' })], comments: [summary()] },
    { comments: [summary({ created_at: '2026-10-25T09:59:59Z' })] },
  ]) assert.equal(await inspectReview(options(), fixture(data).api), null);
});

test('later prose, blocking summaries, formal changes, and unresolved threads veto readiness', async () => {
  const after = { id: 35, created_at: '2026-10-25T10:00:20Z' };
  const clean = summary();
  for (const [data, status] of [
    [{ comments: [clean, message(after)] }, 'unverified_bot_message'],
    [{ comments: [summary({ body: 'Do not merge until the bug is fixed.\n\n' + clean.body })] }, 'review_arrived'],
    [{ comments: [clean, summary({ ...after, body: clean.body + '\n\n⚫️ A request can drop data.' })] }, 'review_arrived'],
    [{ comments: [clean], reviews: [review({ state: 'CHANGES_REQUESTED', submitted_at: after.created_at })] }, 'review_arrived'],
    [{ comments: [clean], inline: [comment({ original_commit_id: B, user: { login: 'human' } })] }, 'history_pending'],
  ]) {
    const r = await inspectReview(options({ waitCi: true, afterReviewId: 99 }), fixture(data).api);
    assert.equal(r.status, status);
    assert.notEqual(r.review_passed, true);
    assert.equal(r.ci.state, 'success');
  }
});

test('active change requests belong to each reviewer and survive comments and review cursors', async () => {
  const maintainer = { login: 'maintainer', type: 'User', id: 27 };
  const request = review({ user: maintainer, state: 'CHANGES_REQUESTED', submitted_at: since });
  const opts = options({ afterReviewId: 99 });
  const settings = { comments: [summary()] };
  const later = { id: 15, user: maintainer };
  const pending = await inspectReview(opts, fixture({ ...settings, reviews: [request, review(later), approval()] }).api);
  assert.equal(pending.status, 'review_arrived');
  assert.equal(pending.review.active_change_requests[0].user.login, 'maintainer');
  for (const decision of [review({ ...later, state: 'APPROVED' }), { ...request, state: 'DISMISSED' }]) {
    const reviews = decision.id === request.id ? [decision] : [request, decision];
    const passed = await inspectReview(opts, fixture({ ...settings, reviews }).api);
    assert.equal(passed.review_passed, true);
    assert.deepEqual(passed.review.active_change_requests, []);
  }
  for (const active of [request, { ...request, commit_id: B }]) {
    const otherDismissal = review({ ...later, state: 'DISMISSED' });
    const blocked = await inspectReview(opts, fixture({ ...settings, reviews: [active, otherDismissal] }).api);
    assert.equal(blocked.review_passed, false);
    assert.deepEqual(blocked.review.active_change_requests.map(item => item.id), [active.id]);
    assert.equal(blocked.review.active_change_requests[0].commit_id, active.commit_id);
  }
});

test('a clean heading alongside conflicting overview text or a bare bot reply cannot pass automatically', async () => {
  const bodies = ['No new blocking findings in this push.',
    summary().body.replace('The waiter applies the owner’s review policy.', 'This can lead to data loss.')];
  for (const body of bodies) {
    const r = await inspectReview(options(), fixture({ comments: [message({ body })] }).api);
    assert.equal(r.status, 'unverified_bot_message');
    assert.equal(r.review_passed, null);
  }
  const blocking = summary({ body: summary().body.replace('The waiter applies the owner’s review policy.',
    'This can lose saved data and needs a fix before shipping.') });
  const r = await inspectReview(options(), fixture({ comments: [blocking] }).api);
  assert.equal(r.review_passed, false);
});

test('a CI rerun started during final review reads supersedes the earlier attempt', async t => {
  const h = await harness(t, { waitCi: true, timeoutMs: 0 });
  const f = fixture({ comments: [summary()], runPages: [[run()], [run()], [run({ run_attempt: 2, status: 'in_progress' })]] });
  const r = await waitForReview(h.opts, { ...h.deps, api: f.api });
  assert.equal(r.status, 'timeout');
  assert.equal(r.review_passed, true);
  assert.equal(r.ci.state, 'pending');
});

test('semantic triage uses the latest trusted body and server activity, with no requirement for English', async () => {
  const comments = [message({ body: '已审完本轮变更，没有阻塞问题，可以合入。' })];
  const needs = await inspectReview(options(), fixture({ comments }).api);
  assert.equal(needs.status, 'unverified_bot_message');
  const opts = options({ cleanSummaryDigest: needs.review.summary.digest });
  const passed = await inspectReview(opts, fixture({ comments }).api);
  assert.equal(passed.review_passed, true);
  assert.equal(passed.review.summary.assessment, 'semantic');
  for (const data of [
    { comments: [message({ body: comments[0].body + ' 仍需修正数据丢失。' })] },
    { comments, activity: [activity({ id: 73, activity_type: 'force_push' })] },
  ]) {
    const stale = await inspectReview(opts, fixture(data).api);
    assert.equal(stale.status, 'unverified_bot_message');
    assert.equal(stale.review_passed, null);
  }
});

test('review pass and final gates remain independent', async () => {
  for (const [data, status] of [
    [{ heads: [pr({ labels: [{ name: 'blocked' }] })] }, 'merge_blocked'],
    [{ runs: [run({ conclusion: 'failure' })] }, 'ci_failed'],
  ]) {
    const r = await inspectReview(options({ waitCi: true }), fixture({ comments: [summary()], ...data }).api);
    assert.equal(r.status, status);
    assert.equal(r.review_passed, true);
  }
});

test('a changed push identity or summary during verification withholds a previously clean verdict', async () => {
  for (const mutation of [
    { activityReads: [[activity()], [activity({ id: 73, activity_type: 'force_push' })]] },
    { commentReads: [[summary()], [summary(), message({ id: 99 })]] },
    { reviewReads: [[], [review({ state: 'CHANGES_REQUESTED' })]] },
  ]) {
    const r = await inspectReview(options(), fixture({ comments: [summary()], ...mutation }).api);
    assert.equal(r.status, 'evidence_incomplete');
    assert.equal(r.review_passed, null);
  }
});

test('empty formal review gets bounded evidence grace and can yield to arriving feedback', async t => {
  for (const arrive of [false, true]) {
    const h = await harness(t);
    const api = fixture(() => ({ reviews: [review({ body: arrive && h.now() > Date.parse(since) ? 'Fix this path' : '' })] })).api;
    const r = await waitForReview(h.opts, { ...h.deps, api });
    assert.equal(r.status, arrive ? 'review_arrived' : 'evidence_incomplete');
    assert.equal(h.now() - Date.parse(since), arrive ? 1000 : 2000);
  }
});

test('thread pagination keeps unresolved history and human replies, excluding resolved threads', async () => {
  const inline = [comment({ commit_id: B, pull_request_review_id: 8 }), comment({ id: 51, node_id: 'root51', commit_id: B }),
    comment({ id: 52, node_id: 'reply52', in_reply_to_id: 50, user: { login: 'owner' } })];
  const pages = [{ nodes: [{ id: 't51', isResolved: true, comments: { nodes: [{ id: 'root51' }] } }],
    pageInfo: { hasNextPage: true, endCursor: 'page1' } },
  { nodes: [{ id: 't50', isResolved: false, comments: { nodes: [{ id: 'root50' }] } }], pageInfo: { hasNextPage: false } }];
  const r = await inspectReview(options(), fixture({ reviews: [approval()], inline, threadPages: pages }).api);
  assert.equal(r.threads.historical.length, 1);
  assert.deepEqual(r.threads.historical[0].comments.map(c => c.id), [50, 52]);
});

test('missing thread roots are evidence gaps; malformed pagination is an error', async () => {
  const page = { nodes: [{ isResolved: false, comments: { nodes: [{ id: 'missing' }] } }], pageInfo: { hasNextPage: false } };
  assert.equal((await inspectReview(options(), fixture({ reviews: [approval()], threadPages: [page] }).api)).status, 'evidence_incomplete');
  await assert.rejects(inspectReview(options(), fixture({ threadPages: [{ nodes: [], pageInfo: { hasNextPage: true, endCursor: null } }] }).api), /cursor/);
});

// CI provenance, latest attempt, actual tested baseline and integration guards.
test('CI succeeds only with trusted workflow, attempt jobs, aggregate check and actual merge parents', async () => {
  const r = await inspectCI(options(), pr(), fixture().api);
  assert.equal(r.state, 'success');
  assert.equal(r.run.attempt, 1);
  assert.equal(r.merge_sha, M);
  assert.equal(r.tested_base, B);
});

test('CI aggregate cannot be removed by additional requested check names', async () => {
  const r = await inspectCI(options({ checks: ['Other'] }), pr(), fixture({ jobs: [job({ name: 'Other' })] }).api);
  assert.equal(r.state, 'unverified');
  assert.ok(r.checks.some(c => c.name === 'CI' && c.reason === 'missing'));
});

test('latest run wins, never older success or wrong event/workflow/PR', async () => {
  const other = [run({ id: 90, run_number: 9, event: 'push' }), run({ id: 91, run_number: 10, path: '.github/workflows/other.yml' }),
    run({ id: 92, run_number: 11, pull_requests: [{ number: 99, head: { sha: A }, base: { ref: 'main' } }] })];
  const r = await inspectCI(options(), pr(), fixture({ runs: [run(), ...other, run({ id: 71, run_number: 8, status: 'in_progress' })],
    jobs: [job({ run_id: 71, status: 'in_progress', conclusion: null })] }).api);
  assert.equal(r.state, 'pending');
  assert.equal(r.run.id, 71);
});

test('new attempt cannot reuse old attempt jobs, checks, or duplicate aggregate names', async () => {
  for (const settings of [{ runs: [run({ run_attempt: 2 })] }, { check: { app: { id: 999 } } },
    { check: { check_suite: { id: 99 } } }, { check: { head_sha: B } },
    { jobs: [job(), job({ id: 92 })] }, { check: { status: 'in_progress' } }]) {
    assert.equal((await inspectCI(options(), pr(), fixture(settings).api)).state, 'unverified');
  }
});

test('new run or rerun during collection invalidates prior success', async () => {
  for (const next of [run({ id: 71, run_number: 8 }), run({ run_attempt: 2 })]) {
    assert.equal((await inspectCI(options(), pr(), fixture({ runPages: [[run()], [next]] }).api)).state, 'pending');
  }
});

test('failure, cancellation, neutral, skipped and timed-out aggregate are not successful', async () => {
  for (const conclusion of ['failure', 'cancelled', 'neutral', 'skipped', 'timed_out']) {
    assert.equal((await inspectCI(options(), pr(), fixture({ jobs: [job({ conclusion })] }).api)).state, 'failed');
  }
  assert.equal((await inspectCI(options(), pr(), fixture({ jobs: [] }).api)).state, 'unverified');
});

test('actual checkout parents distinguish stale base, wrong head and missing proof', async () => {
  assert.equal((await inspectCI(options(), pr(), fixture({ commit: { sha: M, parents: [{ sha: C }, { sha: A }] } }).api)).state, 'stale_base');
  for (const settings of [{ log: 'no checkout proof' }, { commit: { sha: M, parents: [{ sha: B }, { sha: C }] } },
    { commit: { sha: M, parents: [{ sha: A }] } }])
    assert.equal((await inspectCI(options(), pr(), fixture(settings).api)).state, 'unverified');
  // Advertised PR metadata alone does not override actual checkout evidence.
  assert.equal((await inspectCI(options(), pr(), fixture({ runs: [run({ pull_requests: [{ number: 42, head: { sha: A }, base: { ref: 'main', sha: C } }] })] }).api)).state, 'success');
});

test('checkout parser accepts Unix/Windows commands and rejects multiple different checkouts', () => {
  assert.equal(checkoutRevision(checkoutLog(M)), M);
  assert.equal(checkoutRevision(checkoutLog(M).replace('/usr/bin/git', '"C:\\Program Files\\Git\\bin\\git.exe"')), M);
  assert.equal(checkoutRevision(checkoutLog(M) + checkoutLog(C)), null);
});

test('head/closure/conflict stop before evidence reads and invalidate a collected batch', async () => {
  for (const [extra, status] of [[{ head: { sha: C } }, 'head_changed'], [{ state: 'closed' }, 'pr_closed'],
    [{ mergeable: false }, 'merge_conflict']]) {
    for (const heads of [[pr(extra)], [pr(), pr(extra)]]) {
      const r = await inspectReview(options(), fixture({ heads, reviews: [approval()] }).api);
      assert.equal(r.status, status);
    }
  }
});

test('base changes during or between polls are reported separately from head changes', async t => {
  assert.equal((await inspectReview(options(), fixture({ heads: [pr(), pr({ base: { ref: 'main', sha: C } })], reviews: [approval()] }).api)).status, 'base_changed');
  const h = await harness(t);
  const api = fixture(() => ({ heads: [pr({ base: { ref: 'main', sha: h.now() > Date.parse(since) ? C : B } })] })).api;
  assert.equal((await waitForReview(h.opts, { ...h.deps, api })).status, 'base_changed');
});

test('draft, blocked and unknown mergeability are independent merge blockers, not conflicts', async () => {
  for (const extra of [{ draft: true }, { mergeable_state: 'blocked' }, { mergeable: null }]) {
    const r = await inspectReview(options({ waitCi: true }), fixture({ heads: [pr(extra)], reviews: [approval()] }).api);
    assert.equal(r.status, 'merge_blocked');
    assert.equal(r.review.state, 'approved');
    assert.equal(r.ci.state, 'success');
  }
});
// Polling and bounded automatic recovery.
test('configured normal poll interval is not clamped to the error-backoff cap', async t => {
  const h = await harness(t, { intervalMs: 600000, timeoutMs: 1250000 });
  assert.equal((await waitForReview(h.opts, { ...h.deps, api: fixture().api })).status, 'timeout');
  assert.deepEqual(h.sleeps, [600000, 600000, 50000]);
});

test('one-shot and default deadlines use only reads, with no second round', async t => {
  for (const timeoutMs of [0, parseArgs(args).timeoutMs]) {
    const h = await harness(t, { timeoutMs, intervalMs: 30000 });
    const f = fixture();
    const r = await waitForReview(h.opts, { ...h.deps, api: f.api });
    assert.equal(r.status, 'timeout');
    assert.equal(r.waiting_on, 'review');
    assert.equal(h.now() - Date.parse(since), timeoutMs);
    assert.ok(f.calls.every(c => !c.config.query || c.config.query.startsWith('query ')));
    assert.ok(f.calls.filter(c => c.path.includes('/issues/42/comments')).every(c => c.config.paginate));
    assert.equal(f.calls.filter(c => c.path.endsWith('/pulls/42')).length, 2 * Math.max(1, timeoutMs / 30000));
  }
});

test('rate-limit deadline takes priority over poll backoff', async t => {
  const h = await harness(t, { timeoutMs: 60000 });
  let calls = 0;
  const api = async () => { calls++; throw Object.assign(new Error('HTTP 429'), { transient: true, retryAt: Date.parse(since) + 180000 }); };
  const r = await waitForReview(h.opts, { ...h.deps, api });
  assert.equal(r.status, 'timeout');
  assert.equal(calls, 1);
});

test('a failed last poll preserves the prior observation without calling its CI current', async t => {
  const h = await harness(t, { timeoutMs: 2000, waitCi: true });
  const f = fixture();
  const api = async (...args) => {
    if (h.now() > Date.parse(since)) throw Object.assign(new Error('HTTP 503'), { transient: true });
    return f.api(...args);
  };
  const r = await waitForReview(h.opts, { ...h.deps, api });
  assert.equal(r.status, 'timeout');
  assert.equal(r.waiting_on, 'api');
  assert.equal(r.ci, undefined);
  assert.equal(r.last_observation.ci.state, 'success');
  assert.equal(r.last_observation.observed_at, new Date(since).toISOString());
});

test('final PR read failure leaves successful CI in partial evidence, even during evidence grace', async t => {
  for (const settings of [{ timeoutMs: 0 }, { timeoutMs: 2000 }]) {
    const h = await harness(t, { ...settings, waitCi: true });
    const f = fixture({ reviews: [review()] });
    let failingPollPrReads = 0;
    const api = async (path, config) => {
      const failingPoll = !settings.timeoutMs || h.now() > Date.parse(since);
      if (failingPoll && path.endsWith('/pulls/42') && ++failingPollPrReads === 2)
        throw Object.assign(new Error('HTTP 503 from final PR read'), { transient: true });
      return f.api(path, config);
    };
    const r = await waitForReview(h.opts, { ...h.deps, api });
    assert.equal(r.status, 'timeout');
    assert.equal(r.waiting_on, 'api');
    assert.equal(r.ci, undefined);
    assert.equal(r.partial_observation.ci.state, 'success');
    assert.equal(r.last_observation?.ci.state, settings.timeoutMs ? 'success' : undefined);
  }
});

test('transient errors retain evidence grace and the first fresh poll after Retry-After decides', async t => {
  const h = await harness(t, { waitCi: true });
  const start = Date.parse(since);
  const f = fixture(() => ({ reviews: [review({ id: h.now() > start ? 31 : 12 })] }));
  const api = async (...args) => {
    if (h.now() === start + 1000)
      throw Object.assign(new Error('HTTP 429'), { transient: true, retryAt: start + 4000 });
    return f.api(...args);
  };
  const r = await waitForReview(h.opts, { ...h.deps, api });
  assert.equal(r.status, 'evidence_incomplete');
  assert.equal(r.propagation_grace_expired, true);
  assert.deepEqual(h.sleeps, [1000, 3000]);
  assert.equal(r.review.latest[0].id, 31);
  assert.equal(r.ci.state, 'success');
  assert.equal(r.partial_observation, undefined);
});

test('a thread gap masking unverified CI shares the established evidence deadline', async t => {
  const h = await harness(t, { waitCi: true });
  const gap = [{ nodes: [{ isResolved: false, comments: { nodes: [{ id: 'missing' }] } }],
    pageInfo: { hasNextPage: false } }];
  const api = fixture(() => ({ log: 'checkout revision missing',
    threadPages: h.now() === Date.parse(since) + 1000 ? gap : undefined })).api;
  const r = await waitForReview(h.opts, { ...h.deps, api });
  assert.equal(r.status, 'ci_unverified');
  assert.equal(r.propagation_grace_expired, true);
  assert.deepEqual(h.sleeps, [1000, 1000]);
});

test('a changed head cannot inherit CI evidence from an earlier complete poll', async t => {
  const h = await harness(t, { waitCi: true });
  const f = fixture({ heads: [pr(), pr(), pr({ head: { sha: C } })] });
  const r = await waitForReview(h.opts, { ...h.deps, api: f.api });
  assert.equal(r.status, 'head_changed');
  assert.equal(r.current_head, C);
  assert.equal(r.ci, undefined);
});

test('transient failures back off; fatal errors and external cancellation do not pretend success', async t => {
  const h = await harness(t);
  const successful = fixture({ reviews: [approval()] }).api;
  let first = true;
  const api = async (...args) => { if (first) { first = false; throw Object.assign(new Error('503'), { transient: true }); } return successful(...args); };
  assert.equal((await waitForReview(h.opts, { ...h.deps, api })).status, 'review_arrived');
  assert.deepEqual(h.sleeps, [2000]);
  await assert.rejects(waitForReview(h.opts, { api: async () => { throw new Error('401'); } }), /401/);
  const controller = new AbortController(); controller.abort();
  await assert.rejects(waitForReview(h.opts, { signal: controller.signal }), /abort/i);
});

// Real CLI adapter behavior, without network or credentials.
const http = (data, status = 200, headers = {}) => 'HTTP/2 ' + status + ' response\r\n' +
  Object.entries(headers).map(([key, value]) => key + ': ' + value + '\r\n').join('') + '\r\n' + (typeof data === 'string' ? data : JSON.stringify(data));

test('adapter uses serial GET argv and preserves every paginated page with conditional 304 reads', async () => {
  const calls = [];
  const api = createGithubApi({ execute: async (file, args, config) => {
    assert.equal(file, 'gh'); assert.equal(config.shell, false);
    assert.ok(args.includes('--include'));
    const prior = calls.filter(c => c[1] === args[1]).length; calls.push(args);
    if (prior) { assert.ok(args.includes('If-None-Match: v1')); return { stdout: http('', 304) }; }
    const second = args[1].includes('page=2');
    return { stdout: http(second ? [2] : [1], 200, { etag: 'v1', ...(second ? {} : { link: '<https://api.github.com/repos/acme/githux/items?page=2>; rel="next"' }) }) };
  } });
  for (let i = 0; i < 2; i++) assert.deepEqual(await api('repos/acme/githux/items', { paginate: true }), [1, 2]);
  assert.equal(calls.length, 4);
});

test('normal CLI polling and one-shot diagnosis issue only GETs and GraphQL queries', async t => {
  for (const timeoutMs of [0, 2000]) {
    const h = await harness(t, { timeoutMs });
    const f = fixture();
    const api = createGithubApi({ execute: async (file, command) => {
      assert.equal(file, 'gh');
      const endpoint = command[1];
      const method = command[command.indexOf('--method') + 1];
      const query = endpoint === 'graphql' ? command.at(-1).slice('query='.length) : undefined;
      assert.equal(method, query ? 'POST' : 'GET');
      if (query) assert.match(query, /^query\b/);
      return { stdout: http(await f.api(endpoint, { query })) };
    } });
    assert.equal((await waitForReview(h.opts, { ...h.deps, api })).status, 'timeout');
    assert.equal(f.calls.filter(c => c.path.startsWith('repos/acme/githux/issues/42/comments?')).length, timeoutMs ? 2 : 1);
  }
});

test('the adapter accepts GitHub numeric repository activity links on the expected host', async () => {
  const api = createGithubApi({ execute: async (_file, command) => ({ stdout: http([activity()], 200, {
    link: command[1].includes('after=') ? '' : '<https://api.github.com/repositories/123/activity?after=cursor>; rel="next"',
  }) }) });
  assert.deepEqual(await api('repos/acme/githux/activity?per_page=1'), [activity()]);
  assert.equal((await api('repos/acme/githux/activity?per_page=1', { paginate: true })).length, 2);
});

test('adapter honors Retry-After and primary reset headers; permissions remain fatal', async () => {
  for (const [status, headers, retryAt, transient] of [[429, { 'Retry-After': '180' }, 181000, true],
    [403, { 'X-RateLimit-Remaining': '0', 'X-RateLimit-Reset': '900' }, 900000, true],
    [403, {}, 0, false]]) {
    const api = createGithubApi({ now: () => 1000, execute: async () => { throw Object.assign(new Error('gh failed'), { stdout: http('{}', status, headers) }); } });
    await assert.rejects(api('repos/acme/githux/items'), e => e.retryAt === retryAt && e.transient === transient);
  }
});

test('adapter rejects bad JSON, pagination loops/foreign hosts and GraphQL partial errors/mutations', async () => {
  await assert.rejects(createGithubApi({ execute: async () => ({ stdout: http('not json') }) })('repos/acme/githux/items'), /JSON/);
  const api = createGithubApi({ execute: async () => ({ stdout: http([], 200, { link: '<https://evil.example/items>; rel="next"' }) }) });
  await assert.rejects(api('repos/acme/githux/items', { paginate: true }), /pagination/);
  await assert.rejects(api('graphql', { query: 'mutation { bad }' }), /read-only/);
  const partial = createGithubApi({ execute: async () => ({ stdout: http({ data: {}, errors: [{ message: 'forbidden' }] }) }) });
  await assert.rejects(partial('graphql', { query: 'query { viewer { login } }' }), /GraphQL/);
});

test('adapter text logs and immutable commit evidence can be cached without replaying commands', async () => {
  let reads = 0;
  const api = createGithubApi({ execute: async () => { reads++; return { stdout: http('raw log text') }; } });
  assert.equal(await api('repos/acme/githux/actions/jobs/91/logs', { text: true, immutable: true }), 'raw log text');
  assert.equal(await api('repos/acme/githux/actions/jobs/91/logs', { text: true, immutable: true }), 'raw log text');
  assert.equal(reads, 1);
});

// Every CLI invocation owns an output run ID; stale success is invalidated.
async function quietMain(argv, deps) {
  const write = process.stdout.write;
  let output = '';
  process.stdout.write = chunk => { output += chunk; return true; };
  try { return { code: await main(argv, deps), output: JSON.parse(output) }; }
  finally { process.stdout.write = write; }
}

test('CLI replaces old success with running before querying and persists runtime errors with new run ID', async t => {
  const h = await harness(t); const out = join(h.dir, 'result.json');
  await saveResult(out, { run_id: 'old', status: 'checks_ready' });
  let running;
  const r = await quietMain([...args, '--out', out], { wait: async () => {
    running = JSON.parse(await readFile(out, 'utf8'));
    throw Object.assign(new Error('HTTP 401'), { snapshot: { ci: { state: 'success' } } });
  } });
  const final = JSON.parse(await readFile(out, 'utf8'));
  assert.equal(final.ci, undefined);
  assert.equal(final.waiting_on, 'api');
  assert.equal(final.partial_observation.ci.state, 'success');
  assert.equal(running.status, 'running');
  assert.notEqual(running.run_id, 'old');
  assert.equal(final.status, 'error');
  assert.equal(final.run_id, running.run_id);
  assert.equal(r.code, 1);
});

test('CLI invalid arguments and cancellation overwrite old result instead of leaving success', async t => {
  const h = await harness(t); const out = join(h.dir, 'result.json');
  await saveResult(out, { status: 'checks_ready' });
  const invalid = await quietMain([...args, '--out', out, '--interval-seconds', '0']);
  assert.equal(invalid.code, 1);
  assert.equal(JSON.parse(await readFile(out, 'utf8')).status, 'error');
  const controller = new AbortController();
  const cancelled = await quietMain([...args, '--out', out], { signal: controller.signal, wait: async () => {
    controller.abort(); throw new Error('cancelled');
  } });
  assert.equal(cancelled.code, 130);
  assert.equal(JSON.parse(await readFile(out, 'utf8')).status, 'interrupted');
});

test('cancelling during API backoff persists partial and prior complete observations', async t => {
  const h = await harness(t, { waitCi: true });
  const controller = new AbortController();
  const out = join(h.dir, 'cancelled.json');
  const f = fixture();
  const start = Date.parse(since);
  const api = async (path, config) => {
    if (h.now() > start && path.endsWith('/actions/workflows/ci.yml'))
      throw Object.assign(new Error('HTTP 503'), { transient: true });
    return f.api(path, config);
  };
  const sleep = async (ms, signal) => {
    if (h.now() > start) controller.abort();
    signal.throwIfAborted();
    await h.deps.sleep(ms);
  };
  const r = await quietMain([...args, '--out', out], { signal: controller.signal,
    wait: (_options, deps) => waitForReview(h.opts, { ...h.deps, signal: deps.signal, api, sleep }) });
  assert.equal(r.code, 130);
  const final = JSON.parse(await readFile(out, 'utf8'));
  assert.equal(final.waiting_on, 'api');
  assert.equal(final.ci, undefined);
  assert.equal(final.last_observation.ci.state, 'success');
  assert.equal(final.partial_observation.ci.state, 'unavailable');
});

test('a fatal error at the start of a new poll cannot inherit earlier partial evidence', async t => {
  const h = await harness(t, { waitCi: true });
  const f = fixture();
  const api = async (path, config) => {
    if (h.now() > Date.parse(since)) throw new Error('HTTP 403 from next poll');
    if (path.endsWith('/actions/workflows/ci.yml')) throw Object.assign(new Error('HTTP 503'), { transient: true });
    return f.api(path, config);
  };
  const r = await quietMain(args, { wait: () => waitForReview(h.opts, { ...h.deps, api }) });
  assert.equal(r.code, 1);
  assert.match(r.output.message, /403 from next poll/);
  assert.equal(r.output.partial_observation, undefined);
});

test('CLI will not use the retry journal as result output, even on parse errors', async t => {
  const h = await harness(t);
  const retired = join(h.dir, 'retry.json');
  await writeFile(retired, 'preserve');
  const r = await quietMain([...args, '--out', retired, '--retry-state', retired, '--unknown', 'true']);
  assert.equal(r.code, 1);
  assert.equal(await readFile(retired, 'utf8'), 'preserve');
});

test('result files replace atomically and have no leftover temporary files', async t => {
  const h = await harness(t); const out = join(h.dir, 'result.json');
  await saveResult(out, { status: 'running' }); await saveResult(out, { status: 'timeout' });
  assert.equal(JSON.parse(await readFile(out, 'utf8')).status, 'timeout');
});
test('current standalone findings, lagging threads and resolved comments retain their distinct states', async () => {
  const inline = [comment()];
  const standalone = await inspectReview(options(), fixture({ inline }).api);
  assert.equal(standalone.status, 'review_arrived');
  assert.equal(standalone.review.inline[0].commit_id, A);
  const missing = fixture({ reviews: [approval()], reviewInline: inline });
  assert.equal((await inspectReview(options(), missing.api)).status, 'review_arrived');
  const resolved = fixture({ reviews: [approval()], reviewInline: inline, threadPages: [{
    nodes: [{ id: 'resolved-thread', isResolved: true, comments: { nodes: [{ id: inline[0].node_id }] } }],
    pageInfo: { hasNextPage: false },
  }] });
  const resolvedResult = await inspectReview(options(), resolved.api);
  assert.equal(resolvedResult.review.state, 'approved');
  assert.deepEqual(resolvedResult.threads.resolved_comment_ids, [inline[0].id]);
  const stale = await inspectReview(options(), fixture({ reviews: [approval()], inline: [comment({ original_commit_id: B })] }).api);
  assert.equal(stale.status, 'history_pending');
  assert.equal(stale.review.inline.length, 0);
  assert.equal(stale.threads.historical.length, 1);
});

test('human current threads remain a separate blocker without becoming Proval findings', async () => {
  const r = await inspectReview(options(), fixture({ reviews: [approval()], inline: [comment({ user: { login: 'human' }, pull_request_review_id: 999 })] }).api);
  assert.equal(r.review.state, 'approved');
  assert.equal(r.status, 'history_pending');
  assert.ok(r.next_actions.includes('verify_review_threads'));
});

test('Draft or blocked transition during final read retains the integration blocker', async () => {
  for (const extra of [{ draft: true }, { mergeable_state: 'blocked' }]) {
    assert.equal((await inspectReview(options({ waitCi: true }), fixture({ reviews: [approval()], heads: [pr(), pr(extra)] }).api)).status, 'merge_blocked');
  }
});

test('only the exact standalone request from a plausible human initiator supersedes the evidence', async () => {
  const variants = [trigger({ body: '@nocpiun-proval review' }), trigger({ body: '@codex review' }),
    trigger({ body: 'Please review @nocpiun-proval' }), trigger({ user: bot }),
    trigger({ author_association: 'NONE' })];
  for (const comments of [variants, [...variants, trigger()]]) {
    const r = await inspectReview(options({ since }), fixture({ comments, reviews: [approval()] }).api);
    assert.equal(r.status, comments.length === variants.length ? 'review_arrived' : 'trigger_changed');
  }
});

test('conditional pagination follows updated Link even when page content is unchanged', async () => {
  let count = 0;
  const api = createGithubApi({ execute: async (_file, args) => {
    count++;
    if (count === 1) return { stdout: http([1], 200, { etag: 'v1' }) };
    if (count === 2) return { stdout: http('', 304, { link: '<https://api.github.com/repos/acme/githux/items?page=2>; rel="next"' }) };
    assert.ok(args[1].includes('page=2'));
    return { stdout: http([2]) };
  } });
  assert.deepEqual(await api('repos/acme/githux/items', { paginate: true }), [1]);
  assert.deepEqual(await api('repos/acme/githux/items', { paginate: true }), [1, 2]);
});

test('in-flight requests are cancelled by the overall deadline', async () => {
  let aborted = false;
  const api = (_path, { signal }) => new Promise((_, reject) => signal.addEventListener('abort', () => {
    aborted = true; reject(new Error('aborted'));
  }, { once: true }));
  assert.equal((await waitForReview(options({ timeoutMs: 20 }), { api })).status, 'timeout');
  assert.equal(aborted, true);
});
test('stale PR base metadata cannot stand in for the current target branch', async () => {
  const r = await inspectReview(options({ waitCi: true }), fixture({ reviews: [approval()], targets: [C] }).api);
  assert.equal(r.status, 'base_changed');
  assert.equal(r.integration.pr_base_sha, B);
  assert.equal(r.integration.base_sha, C);
  assert.equal(r.ci.tested_base, B);
});

test('text-log argv is accepted by the installed gh CLI without version-specific flags', async () => {
  const api = createGithubApi({ execute: async (file, args, config) => {
    assert.deepEqual(args, ['api', 'repos/acme/githux/actions/jobs/91/logs', '--hostname', 'github.com', '--method', 'GET', '--include']);
    // --help exercises gh's real flag parser without network or authentication.
    const help = execFileSync(file, [...args, '--help'], { ...config, stdio: 'pipe' });
    assert.match(help, /--include/);
    return { stdout: http(checkoutLog(M)) };
  } });
  assert.equal(checkoutRevision(await api('repos/acme/githux/actions/jobs/91/logs', { text: true })), M);
});

test('headerless EOF and upstream failures back off and recover; invalid CLI flags remain fatal', async t => {
  for (const [detail, transient] of [['Get "https://api.github.com/repos/acme/githux": EOF', true],
    ['HTTP 502: Bad Gateway', true], ['unknown flag: --bad-option', false]]) {
    const broken = createGithubApi({ execute: async () => { throw Object.assign(new Error('gh failed'), { stderr: detail }); } });
    await assert.rejects(broken('repos/acme/githux'), e => e.transient === transient);
    if (!transient) continue;
    const h = await harness(t);
    const good = fixture({ reviews: [approval()] }).api;
    let first = true;
    const api = async (...args) => { if (first) { first = false; return broken(...args); } return good(...args); };
    assert.equal((await waitForReview(h.opts, { ...h.deps, api })).status, 'review_arrived');
    assert.deepEqual(h.sleeps, [2000]);
  }
});


test('new gh escape gate retries a captured text GET once only when explicitly supported', async () => {
  const notice = 'the response contains terminal escape sequences; pass --allow-escape-sequences to output it anyway';
  for (const failTwice of [false, true]) {
    const calls = [];
    const api = createGithubApi({ execute: async (_file, args, config) => {
      calls.push([...args]);
      assert.equal(config.shell, false);
      if (calls.length === 1 || failTwice) throw Object.assign(new Error('gh failed'), { stdout: http('', 200), stderr: notice });
      return { stdout: http(checkoutLog(M)) };
    } });
    const read = api('repos/acme/githux/actions/jobs/91/logs', { text: true });
    if (failTwice) await assert.rejects(read, /terminal escape sequences/);
    else assert.equal(checkoutRevision(await read), M);
    assert.equal(calls.length, 2);
    assert.equal(calls[0].includes('--allow-escape-sequences'), false);
    assert.deepEqual(calls[1], [...calls[0], '--allow-escape-sequences']);
  }
  let calls = 0;
  const unsupported = createGithubApi({ execute: async () => { calls++; throw Object.assign(new Error('gh failed'), { stderr: 'unknown flag: --include' }); } });
  await assert.rejects(unsupported('repos/acme/githux/actions/jobs/91/logs', { text: true }), /unknown flag/);
  assert.equal(calls, 1);
});


test('owner blocked label collects formal approval but prevents readiness with or without CI', async () => {
  for (const waitCi of [false, true]) for (const name of ['blocked', 'Blocked']) {
    const f = fixture({ heads: [pr({ labels: [{ name: 'pending' }, { name }] })], reviews: [approval()] });
    const r = await inspectReview(options({ waitCi }), f.api);
    assert.equal(r.status, 'merge_blocked');
    assert.deepEqual(r.integration.blockers, ['blocked_label']);
    assert.ok(r.next_actions.includes('wait_for_owner_unblock'));
    assert.equal(r.review.state, 'approved');
    assert.equal(r.ci.state, waitCi ? 'success' : 'not_requested');
    assert.ok(f.calls.some(c => c.path.includes('/reviews?')));
  }
});

test('blocked added during evidence collection invalidates success with or without wait-ci', async () => {
  for (const waitCi of [false, true]) {
    const f = fixture({ reviews: [approval()], heads: [pr(), pr({ labels: [{ name: 'blocked' }] })] });
    const r = await inspectReview(options({ waitCi }), f.api);
    assert.equal(r.status, 'merge_blocked');
    assert.deepEqual(r.integration.blockers, ['blocked_label']);
  }
});

test('removing blocked permits a fresh check; pending does not mean blocked or manual acceptance', async () => {
  assert.equal((await inspectReview(options(), fixture({ heads: [pr({ labels: [{ name: 'blocked' }] })], reviews: [approval()] }).api)).status, 'merge_blocked');
  for (const labels of [[], [{ name: 'pending' }], [{ name: 'blocked-by-ci' }]]) {
    const r = await inspectReview(options({ waitCi: true }), fixture({ heads: [pr({ labels })], reviews: [approval()] }).api);
    assert.equal(r.status, 'review_arrived');
    assert.deepEqual(r.integration.labels, labels.map(label => label.name));
    assert.equal(r.review_passed, null);
    assert.ok(r.next_actions.includes('assess_review'));
  }
});

test('missing or malformed labels fail closed on both initial and final PR reads', async () => {
  for (const labels of [undefined, null, {}, [null], [{ name: 2 }]])
    for (const heads of [[pr({ labels })], [pr(), pr({ labels })]])
      await assert.rejects(inspectReview(options(), fixture({ heads, reviews: [approval()] }).api), /PR labels/);
});

test('blocked pending reviews keep polling until current feedback arrives', async t => {
  const h = await harness(t, { waitCi: true });
  const f = fixture(() => ({ heads: [pr({ labels: [{ name: 'blocked' }] })],
    reviews: h.now() - Date.parse(since) >= 2000 ? [review({ body: 'Fix the missing guard.' })] : [] }));
  const r = await waitForReview(h.opts, { ...h.deps, api: f.api });
  assert.deepEqual(h.sleeps, [1000, 1000]);
  assert.equal(r.status, 'review_arrived');
  assert.equal(r.review.state, 'feedback');
  assert.equal(r.review.reviews[0].body, 'Fix the missing guard.');
  assert.deepEqual(r.integration.blockers, ['blocked_label']);
  assert.ok(r.next_actions.includes('wait_for_owner_unblock'));
  assert.equal(r.ci.state, 'success');
  assert.equal(r.review_passed, false);
});

test('blocked label changes during polling do not lose review or final label state', async t => {
  for (const removing of [false, true]) {
    const h = await harness(t, { waitCi: true });
    const f = fixture(() => {
      const elapsed = h.now() - Date.parse(since);
      const blocked = removing ? elapsed < 2000 : elapsed >= 1000;
      return { heads: [pr({ labels: blocked ? [{ name: 'blocked' }] : [] })],
        reviews: elapsed < 2000 ? [] : [approval()] };
    });
    const r = await waitForReview(h.opts, { ...h.deps, api: f.api });
    assert.deepEqual(h.sleeps, [1000, 1000]);
    assert.equal(r.status, removing ? 'review_arrived' : 'merge_blocked');
    assert.equal(r.integration.labels.includes('blocked'), !removing);
  }
});

test('removing blocked during final read uses fresh labels for readiness', async () => {
  const r = await inspectReview(options({ waitCi: true }), fixture({ reviews: [approval()],
    heads: [pr({ labels: [{ name: 'blocked' }] }), pr()] }).api);
  assert.equal(r.status, 'review_arrived');
  assert.deepEqual(r.integration.blockers, []);
});

test('blocked formal approval still waits for requested CI before reporting merge blocker', async t => {
  const h = await harness(t, { waitCi: true });
  const f = fixture(() => ({ heads: [pr({ labels: [{ name: 'blocked' }] })], reviews: [approval()],
    runs: [run({ status: h.now() < Date.parse(since) + 2000 ? 'in_progress' : 'completed' })] }));
  const r = await waitForReview(h.opts, { ...h.deps, api: f.api });
  assert.deepEqual(h.sleeps, [1000, 1000]);
  assert.equal(r.status, 'merge_blocked');
  assert.equal(r.ci.state, 'success');
});

test('blocked does not hide unbound review messages, CI failures or unresolved history', async () => {
  const cases = [
    { comments: [message({ body: 'Review could not be completed.' })], status: 'unverified_bot_message' },
    { reviews: [approval()], jobs: [job({ conclusion: 'failure' })], status: 'ci_failed' },
    { reviews: [approval()], inline: [comment({ commit_id: B, pull_request_review_id: 8 })], status: 'history_pending' },
  ];
  for (const data of cases) {
    const r = await inspectReview(options({ since, waitCi: true }), fixture({ ...data, heads: [pr({ labels: [{ name: 'blocked' }] })] }).api);
    assert.equal(r.status, data.status);
    assert.ok(r.integration.blockers.includes('blocked_label'));
    assert.ok(r.next_actions.includes('wait_for_owner_unblock'));
  }
});

test('blocked pending review times out with evidence in read-only mode', async t => {
  for (const timeoutMs of [0, 2000]) {
    const h = await harness(t, { timeoutMs });
    const r = await waitForReview(h.opts, { ...h.deps, api: fixture({ heads: [pr({ labels: [{ name: 'blocked' }] })] }).api });
    assert.equal(r.status, 'timeout');
    assert.equal(r.waiting_on, 'review');
    assert.equal(r.review.state, 'pending');
    assert.ok(r.integration.blockers.includes('blocked_label'));
    assert.equal(h.now() - Date.parse(since), timeoutMs);
    }
});
