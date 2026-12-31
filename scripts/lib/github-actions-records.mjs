import {createHash} from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {execFileSync} from 'node:child_process';
import {setTimeout as pause} from 'node:timers/promises';

// Authenticated, bounded reads of GitHub Actions runs, jobs and artifacts.
// Every reader refuses a partial, changing or unidentified response instead of
// returning it, so an empty result is always a measured one.
const sha = /^[0-9a-f]{40}$/;
const id = /^[1-9][0-9]*$/;
const liveStates = new Set(['queued', 'requested', 'waiting', 'pending', 'in_progress']);
export function runIsLive(status) {
  return liveStates.has(status);
}
const completedConclusions = new Set(['success', 'failure', 'cancelled', 'timed_out', 'action_required', 'neutral', 'skipped', 'stale', 'startup_failure']);
export function conclusionIsKnown(conclusion) {
  return completedConclusions.has(conclusion);
}
// Refuse an unqualified large census rather than spend unbounded API calls.
const censusLimit = 1000;

export function refuse(reason, diagnostic) {
  const error = new Error(`GITHUB_RECORDS reason=${reason}`);
  if (diagnostic) error.diagnostic = diagnostic;
  throw error;
}

const diagnosticFields = {
  status: /^[1-5][0-9]{2}$/, ratelimit_remaining: /^[0-9]{1,9}$/, ratelimit_limit: /^[0-9]{1,9}$/,
  ratelimit_reset: /^[0-9]{1,12}$/, ratelimit_resource: /^[a-z_]{1,32}$/,
  attempts: /^[1-9][0-9]{0,5}$/,
};

function publicReadDiagnostic(error) {
  return Object.fromEntries(Object.entries(diagnosticFields)
    .filter(([name, shape]) => shape.test(String(error?.diagnostic?.[name] ?? '')))
    .map(([name]) => [name,error.diagnostic[name]]));
}

/** The one public failure line. The reason is a closed token; the diagnostic carries only
 * HTTP status and rate-limit fields, never an endpoint, repository, run id or message prose.
 * @param {unknown} error @param {string} fallback
 * @returns {{reason:string, line:string}} */
export function refusal(error, fallback) {
  const reason = /^GITHUB_RECORDS reason=([a-z_]+)$/.exec(error?.message)?.[1] ?? fallback;
  const fields = Object.entries(publicReadDiagnostic(error)).map(([name,value]) => `${name}=${value}`);
  return {reason, line: ['GITHUB_RECORDS', `reason=${reason}`, ...fields].join(' ')};
}

function artifactFileFromZip(bytes, filename) {
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'harn-artifact-'));
  try {
    const archive = path.join(scratch, 'artifact.zip');
    fs.writeFileSync(archive, bytes, { mode: 0o600 });
    const options = {
      env: { PATH: process.env.PATH, LC_ALL: 'C' },
      encoding: 'utf8', timeout: 10_000, maxBuffer: 16_384,
    };
    if (execFileSync('unzip', ['-Z1', archive], options).trim() !== filename) {
      refuse('artifact_archive_invalid');
    }
    return execFileSync('unzip', ['-p', archive, filename], {...options, encoding:undefined});
  } finally {
    fs.rmSync(scratch, { recursive: true });
  }
}

function artifactJsonFromZip(bytes, filename) {
  return JSON.parse(artifactFileFromZip(bytes, filename).toString('utf8'));
}

/** Bounds for retrying one refused read. Tests may shorten the backoff. */
export const readRetry = { attempts: 4, backoffMs: 5_000, limitMs: 300_000 };

function rateLimitHeader(response, name) {
  return response.headers?.get?.(`x-ratelimit-${name}`) ?? undefined;
}

/** True when a 403's body names a rate limit. A secondary limit can arrive with
 * primary budget left and no Retry-After, so only its message identifies it. */
async function namesRateLimit(response) {
  try {
    const body = await response.clone().json();
    return typeof body?.message === 'string' && body.message.includes('rate limit');
  } catch {
    return false;
  }
}

/** Milliseconds before retrying a refused read, or undefined when a retry cannot help.
 * A rate limit waits for Retry-After or its reset, and a secondary limit named only
 * by its message backs off; a server error or a dropped connection (no response)
 * backs off. A denial or any other status is final. */
async function readRetryMs(response, attempt) {
  const backoff = readRetry.backoffMs * 2 ** (attempt - 1);
  if (response === null || response.status >= 500) return backoff;
  if (![403, 429].includes(response.status)) return undefined;
  const retryAfter = response.headers?.get?.('retry-after');
  if (retryAfter !== undefined && retryAfter !== null && /^[0-9]+$/.test(retryAfter)) return Number(retryAfter) * 1000;
  const reset = Number(rateLimitHeader(response, 'reset'));
  if (rateLimitHeader(response, 'remaining') === '0' && Number.isFinite(reset)) {
    const wait = Math.max(0, reset * 1000 - Date.now());
    return wait + (wait > 0 ? 1000 : 0);
  }
  return response.status === 429 || await namesRateLimit(response) ? backoff : undefined;
}

/** The one GET path to the GitHub API. A rate limit, a server error or a
 * dropped connection is retried within readRetry's bounds; the last response
 * is returned for the caller to qualify, and a last dropped connection throws. */
async function githubRead(token, url, fetchRecord, knownArtifact = false) {
  for (let attempt = 1; ; attempt += 1) {
    let response = null;
    try {
      response = await fetchRecord(url, {
        headers: { Authorization: `Bearer ${token}`, Accept: 'application/vnd.github+json' },
        signal: AbortSignal.timeout(30_000),
      });
    } catch { /* Transport exceptions can contain private endpoints. */ }
    if (response?.ok) return {response, attempts: attempt};
    const missingArtifact = knownArtifact && response?.status === 404;
    const wait = missingArtifact
      ? readRetry.backoffMs * 2 ** (attempt - 1) : await readRetryMs(response, attempt);
    if (wait === undefined || wait > readRetry.limitMs || attempt >= readRetry.attempts) {
      if (response === null) refuse('github_read_unavailable', {attempts: attempt});
      return {response, attempts: attempt};
    }
    if (wait > 0) await pause(wait);
  }
}

function refusalDiagnostic({response, attempts}) {
  const fields = {status: response.status, attempts};
  for (const name of ['remaining', 'limit', 'reset', 'resource']) {
    const value = rateLimitHeader(response, name);
    if (value !== undefined) fields[`ratelimit_${name}`] = value;
  }
  return fields;
}

async function githubCensus(token, url, field, fetchRecord) {
  if (!token) refuse('read_authority_or_identity_missing');
  const records = [];
  let total;
  for (let page = 1; total === undefined || records.length < total; page += 1) {
    const endpoint = new URL(url);
    endpoint.searchParams.set('per_page', '100');
    endpoint.searchParams.set('page', String(page));
    const read = await githubRead(token, endpoint.toString(), fetchRecord);
    if (!read.response.ok) refuse('census_read_refused', refusalDiagnostic(read));
    const census = await read.response.json();
    if (!Number.isSafeInteger(census?.total_count) || census.total_count < 0
      || census.total_count > censusLimit || !Array.isArray(census[field])
      || (total !== undefined && total !== census.total_count)) {
      refuse('census_unmeasured');
    }
    total = census.total_count;
    if (census[field].length !== Math.min(100, total - records.length)
      || census[field].some(record => !Number.isSafeInteger(record?.id) || record.id < 1)) {
      refuse('census_unmeasured');
    }
    records.push(...census[field]);
  }
  if (new Set(records.map(record => record.id)).size !== records.length) refuse('census_unmeasured');
  return records;
}

/** One bounded census of a workflow's runs, selected by commit or creation time. */
export async function githubWorkflowRuns(token, repository, workflow, selection, fetchRecord = fetch) {
  if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repository)
    || !/^[A-Za-z0-9_.-]+\.ya?ml$/.test(workflow)
    || !selection || Object.keys(selection).some(key => !['head_sha', 'created'].includes(key))
    || (selection.created !== undefined && !/^>=[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$/.test(selection.created))
    || (selection.head_sha !== undefined && !sha.test(selection.head_sha))) {
    refuse('workflow_discovery_identity_invalid');
  }
  return githubCensus(token,
    `https://api.github.com/repos/${repository}/actions/workflows/${workflow}/runs?${new URLSearchParams(selection)}`,
    'workflow_runs', fetchRecord);
}

/** A measured empty array is data; callers still decide ordinary or pending.
 * Partial, duplicate, changing and over-budget reads are never a zero. */
export async function githubArtifactCensus(token, repository, runId, fetchRecord = fetch) {
  if (!/^[^/]+\/[^/]+$/.test(repository) || !id.test(runId)) {
    refuse('artifact_read_identity_invalid');
  }
  return githubCensus(token, `https://api.github.com/repos/${repository}/actions/runs/${runId}/artifacts`,
    'artifacts', fetchRecord);
}

/** One bounded census of the jobs in an exact run attempt. */
export async function githubRunJobs(token,repository,runId,attempt,fetchRecord=fetch) {
  if(typeof repository!=='string'||!/^[^/]+\/[^/]+$/.test(repository)) refuse('run_identity_invalid');
  if(typeof runId!=='string'||!id.test(runId)||!Number.isSafeInteger(attempt)||attempt<1){
    refuse('run_identity_invalid');
  }
  return githubCensus(token,
    `https://api.github.com/repos/${repository}/actions/runs/${runId}/attempts/${attempt}/jobs`,
    'jobs',fetchRecord);
}

/** One authenticated, bounded archive reader. Transport never prints a
 * repository or artifact. */
async function githubArtifactPayload(token, repository, artifact, expected, fetchRecord, extract) {
  if (!token || !/^[^/]+\/[^/]+$/.test(repository)
    || !id.test(expected.runId) || !sha.test(expected.headSha)
    || typeof expected.name !== 'string' || !expected.name
    || !/^(?:candidate-manifest|dependency-security-proof)\.json$/.test(expected.filename)) {
    refuse('artifact_read_identity_invalid');
  }
  if (!Number.isSafeInteger(artifact.id) || artifact.id < 1 || artifact.expired !== false
    || artifact.name !== expected.name
    || String(artifact.workflow_run?.id) !== expected.runId
    || artifact.workflow_run?.head_sha !== expected.headSha
    || !/^sha256:[0-9a-f]{64}$/.test(artifact.digest)
    || !Number.isSafeInteger(artifact.size_in_bytes) || artifact.size_in_bytes < 1
    || artifact.size_in_bytes > 65_536) {
    refuse('artifact_identity_unproven');
  }
  // A finalized archive can be listed before its download is available.
  // Only this identity-checked read may retry a 404.
  const archive = await githubRead(token,
    `https://api.github.com/repos/${repository}/actions/artifacts/${artifact.id}/zip`, fetchRecord, true);
  if (!archive.response.ok) refuse('artifact_read_refused', refusalDiagnostic(archive));
  const bytes = Buffer.from(await archive.response.arrayBuffer());
  if (bytes.length > 65_536
    || `sha256:${createHash('sha256').update(bytes).digest('hex')}` !== artifact.digest) {
    refuse('artifact_digest_mismatch');
  }
  return extract(bytes, expected.filename);
}

export async function githubArtifactJson(token, repository, artifact, expected, fetchRecord = fetch, extract = artifactJsonFromZip) {
  return githubArtifactPayload(token, repository, artifact, expected, fetchRecord, extract);
}

/** Preserve the exact authenticated bytes when a caller verifies a signature. */
export async function githubArtifactFile(token, repository, artifact, expected, fetchRecord = fetch, extract = artifactFileFromZip) {
  return githubArtifactPayload(token, repository, artifact, expected, fetchRecord, extract);
}

/** Response validation belongs here so empty API responses remain unknown. */
export async function githubRecord(token, repository, runId, fetchRecord = fetch, attempt = null) {
  if (!token || !/^[^/]+\/[^/]+$/.test(repository) || !id.test(runId)
    || (attempt !== null && (!Number.isSafeInteger(attempt) || attempt < 1))) {
    refuse('read_authority_or_identity_missing');
  }
  const suffix = attempt === null ? '' : `/attempts/${attempt}`;
  const read = await githubRead(token,
    `https://api.github.com/repos/${repository}/actions/runs/${runId}${suffix}`, fetchRecord);
  if (!read.response.ok) refuse('run_read_refused', refusalDiagnostic(read));
  const record = await read.response.json();
  if (!record || String(record.id) !== runId || typeof record.status !== 'string'
    || !Number.isSafeInteger(record.run_attempt) || record.run_attempt < 1
    || (attempt !== null && record.run_attempt !== attempt)) {
    refuse('run_read_unmeasured');
  }
  return record;
}
