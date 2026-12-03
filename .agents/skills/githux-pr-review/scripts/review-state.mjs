import { createHash } from 'node:crypto';
import { ghApi } from './github-api.mjs';
import { ciRunStillCurrent, inspectCI } from './ci-evidence.mjs';
export const PROVAL = { login: 'nocpiun-proval[bot]', userId: 364227731, appId: 6035246, mention: '@nocpiun-proval' };
const SHA = /^[a-f0-9]{40}$/i;
function event(options, status, extra = {}) {
  return { status, repo: options.repo, pr: options.pr, head: options.head,
    review_passed: null, verdict: 'not_evaluated', ...extra };
}

function inspectHead(options, pr) {
  if (!SHA.test(pr?.head?.sha ?? '') || !['open', 'closed'].includes(pr?.state))
    throw new Error('无效 PR 响应');
  if (pr.state !== 'open') return event(options, 'pr_closed', { merged: Boolean(pr.merged) });
  if (pr.head.sha.toLowerCase() !== options.head)
    return event(options, 'head_changed', { current_head: pr.head.sha });
  // Owner labels are independent of GitHub's mergeable_state/protection settings.
  if (!Array.isArray(pr.labels) || pr.labels.some(label => typeof label?.name !== 'string'))
    throw new Error('Missing or invalid PR labels');
  // Labels gate final readiness, not review collection or timeout recovery.
  // REST mergeable is tri-state: null means GitHub is still computing it.
  // Protection, draft and failing checks are not merge conflicts.
  if (pr.mergeable === false) return event(options, 'merge_conflict', {
    mergeable: false, mergeable_state: pr.mergeable_state ?? null,
    base_ref: pr.base?.ref ?? null, base_sha: pr.base?.sha ?? null,
    message: 'PR 存在合并冲突，pull_request CI 无法启动。同步目标分支并解决冲突，推送后等待新 head 的 Proval 自动审查；继续轮询无法解决冲突。',
  });
  return null;
}


function mergeBlockers(pr) {
  return [pr.labels.some(label => label.name.toLowerCase() === 'blocked') && 'blocked_label',
    pr.draft && 'draft', pr.mergeable == null && 'mergeability_unknown',
    ['blocked', 'behind'].includes(pr.mergeable_state) && pr.mergeable_state].filter(Boolean);
}

function isProval(item) {
  const app = item.performed_via_github_app;
  return item.user?.login === PROVAL.login && item.user?.type === 'Bot' && item.user?.id === PROVAL.userId &&
    (app == null || app.id === PROVAL.appId);
}

function isProvalMessage(item) {
  return isProval(item) && item.performed_via_github_app?.id === PROVAL.appId;
}

function isManualTrigger(item, pr) {
  return item.body === PROVAL.mention && item.user?.type === 'User' && Number.isSafeInteger(item.user.id) &&
    (['OWNER', 'MEMBER', 'COLLABORATOR'].includes(item.author_association) || item.user.id === pr.user?.id);
}

const newestComment = (a, b) => Date.parse(b.created_at) - Date.parse(a.created_at) || b.id - a.id;

async function headArrival(pr, get) {
  const repo = pr.head.repo?.full_name;
  if (!/^[\w.-]+\/[\w.-]+$/.test(repo ?? '') || !pr.head.ref) return null;
  const ref = 'refs/heads/' + pr.head.ref;
  const entries = await get('repos/' + repo + '/activity?ref=' + encodeURIComponent(ref) + '&direction=desc&per_page=1');
  const entry = entries?.[0];
  if (!Array.isArray(entries)) throw new Error('Invalid repository activity');
  if (entry?.ref !== ref || entry.after?.toLowerCase() !== pr.head.sha.toLowerCase() ||
      !['push', 'force_push', 'branch_creation', 'pr_merge', 'merge_queue_merge'].includes(entry.activity_type) ||
      !Number.isSafeInteger(entry.id) || !Number.isFinite(Date.parse(entry.timestamp))) return null;
  return { repo, ref, id: entry.id, head: entry.after, activity_type: entry.activity_type, timestamp: entry.timestamp,
    after: Date.parse(pr.created_at) > Date.parse(entry.timestamp) ? pr.created_at : entry.timestamp };
}

function discussionRound(comments, pr, boundary) {
  if (!boundary) return { messages: [], trigger: null };
  const current = comments.filter(c => Number.isSafeInteger(c.id) && Date.parse(c.created_at) > Date.parse(boundary.after))
    .sort(newestComment);
  const trigger = current.find(c => isManualTrigger(c, pr)) ?? null;
  const messages = current.filter(c => isProvalMessage(c) && (!trigger || newestComment(c, trigger) < 0));
  return { messages, trigger };
}

function assessSummary(comment, arrival, options) {
  if (!comment) return null;
  const body = comment.body ?? '';
  const digest = createHash('sha256').update(JSON.stringify([
    options.repo.toLowerCase(), options.pr, options.head, arrival.repo, arrival.ref, arrival.id, comment.id, body,
  ])).digest('hex');
  const blocking = /^\s*(?:[-*]\s+)?(?:🚨|⚫|\[(?:critical|problem)\])/im.test(body) ||
    /\b(?:(?:do|must|should) not merge|must not be merged|not ready to merge|must be fixed before merging|needs? (?:a fix|to be fixed) before (?:merging|shipping)|recommend (?:fixing|addressing) .+ before merging)\b/i.test(body);
  const parts = body.trim().split(/^## Main Issues[ \t]*\r?$/im);
  const headings = [...parts[0].matchAll(/^## (\S[^\r\n]*)/gm)].map(match => match[1].trim());
  const noBlockers = /^No (?:new )?blocking (?:findings|issues)(?: (?:in|for) this push)?\.?(?:\s+I recommend merging once the current head meets the repository[’']s merge requirements\.)?$/i;
  const clean = parts.length === 2 && headings.length === 1 && headings[0] === 'Overview' && noBlockers.test(parts[1].trim()) &&
    !/```|~~~|\b(?:blocking|blockers?|data loss|los[et] .{0,35}data|needs? (?:a )?fix|requires? (?:a )?fix)\b/i.test(parts[0]);
  const assessment = blocking ? null : clean ? 'automatic' : options.cleanSummaryDigest === digest ? 'semantic' : null;
  return { ...commentEvidence(comment), digest, assessment,
    classification: blocking ? 'blocking' : assessment ? 'clean' : 'needs_triage' };
}

function inlineHead(item) {
  // GitHub can update a line's position after a push. Keep the original commit identity.
  return (item.original_commit_id ?? item.commit_id)?.toLowerCase();
}

function commentEvidence(c) {
  const fields = ['id', 'node_id', 'body', 'created_at', 'updated_at', 'submitted_at', 'state', 'author_association',
    'commit_id', 'original_commit_id', 'pull_request_review_id', 'in_reply_to_id', 'path', 'line', 'start_line', 'side'];
  return { ...Object.fromEntries(fields.filter(k => c[k] !== undefined).map(k => [k, c[k]])),
    url: c.html_url ?? c.url, user: c.user ? { login: c.user.login, type: c.user.type, id: c.user.id } : null,
    app_id: c.performed_via_github_app?.id ?? null };
}

async function readThreads(options, inline, currentReviews, since, api, signal) {
  const [owner, name] = options.repo.split('/');
  const currentIds = new Set(currentReviews.map(r => r.id));
  const result = { state: 'clear', current: [], historical: [], resolved_comment_ids: [] };
  const visited = new Set();
  let cursor = null;
  for (;;) {
    const query = `query { repository(owner:${JSON.stringify(owner)}, name:${JSON.stringify(name)}) {
      pullRequest(number:${options.pr}) { reviewThreads(first:100, after:${JSON.stringify(cursor)}) {
        nodes { id isResolved isOutdated comments(first:1) { nodes { id } } }
        pageInfo { hasNextPage endCursor }
      } }
    } }`;
    const data = await api('graphql', { query, signal });
    const threads = data?.data?.repository?.pullRequest?.reviewThreads;
    if (!Array.isArray(threads?.nodes) || typeof threads.pageInfo?.hasNextPage !== 'boolean')
      throw new Error('Invalid review-thread response');
    for (const thread of threads.nodes) {
      const node = thread?.comments?.nodes?.[0]?.id;
      if (typeof thread?.isResolved !== 'boolean' || typeof node !== 'string')
        throw new Error('Missing review-thread resolution/root');
      const root = inline.find(c => c.node_id === node);
      if (thread.isResolved) {
        if (root) result.resolved_comment_ids.push(...inline.filter(c => c.id === root.id || c.in_reply_to_id === root.id).map(c => c.id));
        continue;
      }
      if (!root) {
        result.state = 'incomplete';
        (result.missing_roots ??= []).push(node);
        continue;
      }
      const current = inlineHead(root) === options.head &&
        (currentIds.has(root.pull_request_review_id) || Date.parse(root.created_at) >= since);
      const entry = { id: thread.id, outdated: thread.isOutdated ?? null,
        // Keep human replies too: their context can explain a disputed finding.
        comments: inline.filter(c => c.id === root.id || c.in_reply_to_id === root.id) };
      result[current ? 'current' : 'historical'].push(entry);
    }
    if (!threads.pageInfo.hasNextPage) break;
    cursor = threads.pageInfo.endCursor;
    if (typeof cursor !== 'string' || !cursor || visited.has(cursor)) throw new Error('Invalid review-thread cursor');
    visited.add(cursor);
  }
  if (result.state !== 'incomplete' && (result.current.length || result.historical.length)) result.state = 'pending';
  return result;
}

function decide(options, snapshot) {
  const { review, threads, ci, integration } = snapshot;
  const actions = [];
  const ownerBlocked = integration.blockers.includes('blocked_label');
  if (ownerBlocked) actions.push('wait_for_owner_unblock');
  if (['feedback', 'approved', 'unverified'].includes(review.state)) actions.push('assess_review');
  if (threads.historical.length) actions.push('verify_historical_threads');
  if (threads.current.length) actions.push('verify_review_threads');
  if (ci.state === 'failed') actions.push('fix_ci');
  if (ci.state === 'stale_base' || ci.state === 'unverified') actions.push('verify_current_base');
  let status = 'waiting';
  if (snapshot.newer_trigger) status = 'trigger_changed';
  else if (review.state === 'feedback') status = 'review_arrived';
  else if (ci.state === 'failed') status = 'ci_failed';
  else if (review.state === 'incomplete' || threads.state === 'incomplete') status = 'evidence_incomplete';
  else if (ci.state === 'stale_base') status = 'base_changed';
  else if (ci.state === 'unverified') status = 'ci_unverified';
  else if (review.state === 'unverified') status = 'unverified_bot_message';
  else if (['approved', 'clean'].includes(review.state) && threads.state === 'pending') status = 'history_pending';
  else if (review.state === 'clean') {
    if (!options.waitCi || ci.state === 'success')
      status = integration.blockers.length ? 'merge_blocked' : options.waitCi ? 'checks_ready' : 'review_completed';
  } else if (review.state === 'approved') {
    if (!options.waitCi || ci.state === 'success')
      status = integration.blockers.length ? 'merge_blocked' : 'review_arrived';
  }
  if (['unverified_bot_message', 'evidence_incomplete', 'ci_unverified', 'trigger_changed'].includes(status)) actions.push('verify_evidence');
  if (status === 'merge_blocked') actions.push('verify_merge_blockers');
  if (status === 'waiting') actions.push('wait');
  const passed = review.state === 'clean' && threads.state === 'clear';
  return event(options, status, { ...snapshot, review_passed: passed ? true : review.state === 'feedback' ? false : null,
    verdict: passed ? 'no_blocking_findings' : review.state === 'feedback' ? 'blocking_findings' : 'not_evaluated',
    next_actions: [...new Set(actions)],
    waiting_on: review.state === 'pending' ? 'review' : ci.state === 'pending' ? 'ci' : null,
    review_received: review.state !== 'pending',
  });
}

export async function inspectReview(options, api = ghApi, signal, observe = () => {}) {
  const base = 'repos/' + options.repo, endpoint = base + '/pulls/' + options.pr;
  const get = path => api(path, { signal });
  const list = path => api(path + '?per_page=100', { signal, paginate: true });
  const pr = await get(endpoint);
  const changed = inspectHead(options, pr);
  if (changed) return changed;
  if (!SHA.test(pr.base?.sha ?? '') || typeof pr.base?.ref !== 'string') throw new Error('Missing PR base identity');
  const targetHead = async ref => {
    const target = await get(base + '/git/ref/heads/' + encodeURIComponent(ref));
    if (target.ref !== 'refs/heads/' + ref || target.object?.type !== 'commit' || !SHA.test(target.object?.sha ?? ''))
      throw new Error('Invalid target branch reference');
    return target.object.sha;
  };
  const advertisedBase = pr.base.sha;
  pr.base = { ...pr.base, sha: await targetHead(pr.base.ref) };
  const integration = { base_sha: pr.base.sha, pr_base_sha: advertisedBase, base_ref: pr.base.ref, mergeable: pr.mergeable,
    draft: Boolean(pr.draft), mergeable_state: pr.mergeable_state, labels: pr.labels.map(label => label.name),
    blockers: mergeBlockers(pr) };
  if (options.expectedBase && options.expectedBase !== pr.base.sha)
    return event(options, 'base_changed', { integration, previous_base: options.expectedBase, next_actions: ['verify_current_base'] });
  const authors = new Set(options.reviewers.map(s => s.toLowerCase()));
  const arrival = authors.has(PROVAL.login) ? await headArrival(pr, get) : null;
  const since = Math.max(Date.parse(pr.created_at), Date.parse(options.since ?? pr.created_at),
    arrival ? Date.parse(arrival.after) : 0);
  if (!Number.isFinite(since)) throw new Error('Missing review time boundary');
  const isReviewer = item => {
    const login = item.user?.login?.toLowerCase();
    return authors.has(login) && (login !== PROVAL.login || isProval(item));
  };
  const recent = (item, at, cursor) => Number.isSafeInteger(item.id) && item.id > cursor && Date.parse(at) >= since;
  const comments = await list(base + '/issues/' + options.pr + '/comments');
  if (!Array.isArray(comments)) throw new Error('Invalid issue comments');
  const { messages: newMessages, trigger } = discussionRound(comments, pr, arrival);
  const summary = assessSummary(newMessages[0], arrival, options);
  const messages = comments.filter(c => authors.has(PROVAL.login) && isProvalMessage(c));
  const newMessageIds = new Set(newMessages.map(c => c.id));
  const all = await list(endpoint + '/reviews');
  if (!Array.isArray(all)) throw new Error('Invalid formal reviews');
  const bySubmission = (a, b) => Date.parse(b.submitted_at) - Date.parse(a.submitted_at) || b.id - a.id;
  const submitted = all.filter(r => Number.isSafeInteger(r.id) && Number.isFinite(Date.parse(r.submitted_at))).sort(bySubmission);
  // GitHub dismisses an individual review in place. An active request can survive a head push.
  const decisions = new Map();
  for (const r of submitted) {
    const login = r.user?.login?.toLowerCase();
    if (login && !decisions.has(login) && (r.user.type !== 'Bot' || isReviewer(r)) &&
        ['CHANGES_REQUESTED', 'APPROVED'].includes(r.state)) decisions.set(login, r);
  }
  const activeRequests = [...decisions.values()].filter(r => r.state === 'CHANGES_REQUESTED');
  const currentReviews = submitted.filter(r => r.commit_id?.toLowerCase() === options.head);
  const reviews = currentReviews.filter(r => isReviewer(r) && recent(r, r.submitted_at, options.afterReviewId) &&
    ['COMMENTED', 'APPROVED', 'CHANGES_REQUESTED', 'DISMISSED'].includes(r.state));
  const latestByAuthor = new Map();
  for (const r of reviews) {
    const login = r.user.login.toLowerCase();
    if (!latestByAuthor.has(login)) latestByAuthor.set(login, r);
    r.comments = await list(endpoint + '/reviews/' + r.id + '/comments');
    if (!Array.isArray(r.comments)) throw new Error('Invalid inline review comments');
  }
  const prComments = await list(endpoint + '/comments');
  if (!Array.isArray(prComments)) throw new Error('Invalid PR inline comments');
  const inline = [...new Map([...reviews.flatMap(r => r.comments), ...prComments].map(c => [c.id, c])).values()];
  const threads = await readThreads(options, inline, reviews, since, api, signal);
  const currentInline = inline.filter(c => isReviewer(c) && !c.in_reply_to_id && inlineHead(c) === options.head &&
    recent(c, c.created_at, 0) && !threads.resolved_comment_ids.includes(c.id));
  const latest = [...latestByAuthor.values()];
  const review = {
    state: 'pending', reason: null, head_arrival: arrival, summary,
    latest: latest.map(commentEvidence),
    active_change_requests: activeRequests.map(commentEvidence),
    reviews: reviews.map(r => ({ ...commentEvidence(r), comments: r.comments.map(commentEvidence) })),
    inline: currentInline.map(commentEvidence),
    messages: newMessages.map(commentEvidence),
    historical_messages: arrival ? messages.filter(c => !newMessageIds.has(c.id)).map(commentEvidence) : [],
    unscoped_messages: arrival ? [] : messages.map(commentEvidence),
  };
  const bodyFeedback = r => r.state === 'COMMENTED' && Boolean(r.body?.trim());
  const contradicts = summary && currentReviews.some(r => isReviewer(r) && bodyFeedback(r) &&
    Date.parse(r.submitted_at) >= Date.parse(summary.created_at));
  if (currentInline.length || activeRequests.length || contradicts || summary?.classification === 'blocking' ||
      (!summary && latest.some(bodyFeedback))) {
    review.state = 'feedback';
  } else if (summary?.classification === 'clean') {
    review.state = 'clean';
  } else if (summary) {
    review.state = 'unverified';
    review.reason = 'Assess the latest Proval comment as a complete review summary';
  } else if (messages.length && !arrival) {
    review.reason = 'GitHub branch activity does not establish the current head arrival';
  } else if (latest.some(r => r.state === 'APPROVED')) {
    review.state = 'approved';
    review.reason = 'Formal approval recorded; awaiting a current Proval summary';
  } else if (latest.length) {
    review.state = 'incomplete';
    review.reason = 'The latest submitted review does not establish approval or show actionable findings';
  }
  const newer = trigger && !summary && trigger.id > options.afterCommentId ? trigger : null;
  for (const thread of [...threads.current, ...threads.historical]) thread.comments = thread.comments.map(commentEvidence);
  const snapshot = { review, threads, ci: { state: 'not_requested' }, integration,
    newer_trigger: newer ? commentEvidence(newer) : null,
    discussion: comments.filter(c => !isProvalMessage(c) &&
      (Date.parse(c.created_at) >= since || c.body?.includes('githux:arbitration-required:v1'))).map(commentEvidence),
  };
  try { if (options.waitCi) snapshot.ci = await inspectCI(options, pr, api, signal); }
  catch (error) { snapshot.ci = { state: 'unavailable', message: error.message }; error.snapshot = snapshot; throw error; }
  let last, finalBase;
  try {
    if (review.state === 'clean' && threads.state === 'clear') {
      const endComments = await list(base + '/issues/' + options.pr + '/comments');
      if (!Array.isArray(endComments)) throw new Error('Invalid issue comments');
      const endArrival = await headArrival(pr, get);
      const end = discussionRound(endComments, pr, endArrival).messages[0];
      const sameEvidence = (before, after) => Array.isArray(after) &&
        JSON.stringify(before.map(commentEvidence)) === JSON.stringify(after.map(commentEvidence));
      if (endArrival?.id !== arrival.id || endArrival?.ref !== arrival.ref || endArrival?.repo !== arrival.repo ||
          end?.id !== summary.id || end?.body !== summary.body || end?.created_at !== summary.created_at ||
          !sameEvidence(all, await list(endpoint + '/reviews')) ||
          !sameEvidence(prComments, await list(endpoint + '/comments')) ||
          (await readThreads(options, inline, reviews, since, api, signal)).state !== 'clear') {
        review.state = 'incomplete';
        review.reason = 'GitHub head arrival or review evidence changed during verification';
      } else if (snapshot.ci.state === 'success' && !await ciRunStillCurrent(options, pr, snapshot.ci.run, api, signal)) {
        snapshot.ci = { state: 'pending', reason: 'CI run/attempt changed during final review verification' };
      }
    }
    last = await get(endpoint);
    const invalidated = inspectHead(options, last);
    if (invalidated) return invalidated;
    finalBase = last.base?.ref === pr.base.ref ? await targetHead(last.base.ref) : null;
    if (review.state === 'clean' && (last.head.ref !== pr.head.ref || last.head.repo?.full_name !== pr.head.repo?.full_name)) {
      review.state = 'incomplete';
      review.reason = 'The PR source ref changed during verification';
    }
  } catch (error) { error.snapshot = snapshot; throw error; }
  if (finalBase !== pr.base.sha || last.base?.ref !== pr.base.ref)
    return event(options, 'base_changed', { ...snapshot, current_base: { ref: last.base?.ref, sha: finalBase }, next_actions: ['verify_current_base'] });
  integration.labels = last.labels.map(label => label.name);
  integration.mergeable = last.mergeable;
  integration.draft = Boolean(last.draft);
  integration.mergeable_state = last.mergeable_state;
  integration.blockers = mergeBlockers(last);
  const result = decide(options, snapshot);
  observe(result);
  return result.status === 'waiting' ? null : result;
}
export { event, inspectHead };
