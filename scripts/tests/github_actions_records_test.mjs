import assert from 'node:assert/strict';
import test from 'node:test';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {createHash} from 'node:crypto';
import {
  githubArtifactCensus, githubArtifactJson, githubRecord, githubRunJobs, githubWorkflowRuns, readRetry, refusal,
} from '../lib/github-actions-records.mjs';
import {archiveJson} from './fixtures/artifact_archive.mjs';

const repository = 'burin-labs/harn';
const headSha = 'a'.repeat(40);
const run = {id: 42, run_attempt: 2, head_sha: headSha, status: 'in_progress'};

test('historical attempt reads cannot silently substitute the latest attempt', async () => {
  const reading = { ...run, status: 'completed', conclusion: 'cancelled' };
  const requested = [];
  const fetchRecord = async url => {
    requested.push(url);
    return { ok: true, json: async () => reading };
  };
  assert.deepEqual(await githubRecord('fixture-read', repository, '42', fetchRecord, 2), reading);
  assert.equal(requested[0], 'https://api.github.com/repos/burin-labs/harn/actions/runs/42/attempts/2');
  await assert.rejects(() => githubRecord('fixture-read', repository, '42', fetchRecord, 1), /run_read_unmeasured/);
  await assert.rejects(() => githubRecord('fixture-read', repository, '42', fetchRecord, 0), /read_authority_or_identity_missing/);
});

test('artifact discovery measures complete pages and refuses false zero or partial custody', async () => {
  const artifacts = Array.from({ length: 101 }, (_, index) => ({ id: index + 1 }));
  const calls = [];
  const read = pages => githubArtifactCensus('fixture-read', 'acme/widget-host', '73', async url => {
    calls.push(url);
    return { ok: true, json: async () => pages[Number(new URL(url).searchParams.get('page')) - 1] };
  });
  assert.deepEqual(await read([{ total_count: 0, artifacts: [] }]), []);
  assert.deepEqual(await read([
    { total_count: 101, artifacts: artifacts.slice(0, 100) },
    { total_count: 101, artifacts: artifacts.slice(100) },
  ]), artifacts);
  assert.ok(calls.at(-1).endsWith('per_page=100&page=2'));
  for (const pages of [
    [{}], [{ total_count: 1, artifacts: [] }], [{ total_count: 1001, artifacts: [] }],
    [{ total_count: 2, artifacts: [{ id: 1 }, { id: 1 }] }],
    [{ total_count: 101, artifacts: artifacts.slice(0, 100) }, { total_count: 100, artifacts: [] }],
    [{ total_count: 101, artifacts: artifacts.slice(0, 100) }, { total_count: 101, artifacts: [] }],
  ]) await assert.rejects(() => read(pages), /census_unmeasured/);
});

test('a refused census read carries status and rate limit, retries one exhausted limit, and prints no endpoint', async () => {
  const headers = values => ({ get: name => values[name] });
  const refused = (status, values) => ({ ok: false, status, headers: headers(values) });
  const read = fetchRecord => githubArtifactCensus('fixture-read', 'acme/widget-host', '73', fetchRecord);
  const error = await read(async () => refused(403, {
    'x-ratelimit-remaining': '0', 'x-ratelimit-limit': '5000', 'x-ratelimit-resource': 'core',
    'x-ratelimit-reset': '4102444800',
  })).then(() => assert.fail('a refused read must reject'), failure => failure);
  assert.equal(error.message, 'GITHUB_RECORDS reason=census_read_refused');
  const { reason, line } = refusal(error, 'fallback_reason');
  assert.equal(reason, 'census_read_refused');
  assert.equal(line, 'GITHUB_RECORDS reason=census_read_refused status=403 '
    + 'ratelimit_remaining=0 ratelimit_limit=5000 ratelimit_reset=4102444800 ratelimit_resource=core attempts=1');
  assert.ok(!/widget-host|acme|73/.test(line), 'the public line never names the repository or run');
  const forged = Object.assign(new Error('x'), { diagnostic: { status: 'acme/widget-host', ratelimit_resource: 'a b' } });
  assert.equal(refusal(forged, 'fallback_reason').line, 'GITHUB_RECORDS reason=fallback_reason');
  let reads = 0;
  assert.deepEqual(await read(async () => {
    reads += 1;
    if (reads === 1) return refused(429, { 'x-ratelimit-remaining': '0', 'x-ratelimit-reset': '1' });
    return { ok: true, json: async () => ({ total_count: 0, artifacts: [] }) };
  }), []);
  assert.equal(reads, 2);
  reads = 0;
  await assert.rejects(() => read(async () => { reads += 1; return refused(403, { 'x-ratelimit-remaining': '7' }); }),
    /census_read_refused/);
  assert.equal(reads, 1, 'a refusal with budget left is not a rate limit and is not retried');
});

test('a run read retries a rate limit, a server error or a dropped connection, and fails a denial at once', async () => {
  const backoff = readRetry.backoffMs;
  readRetry.backoffMs = 0;
  try {
    const headers = values => ({ get: name => values[name] });
    const refused = (status, values = {}, body = { message: 'Resource not accessible by integration' }) =>
      ({ ok: false, status, headers: headers(values), clone: () => ({ json: async () => body }) });
    const secondary = { message: 'You have exceeded a secondary rate limit. Please wait a few minutes before you try again.' };
    const run = { id: 73, status: 'in_progress', run_attempt: 1 };
    const read = replies => {
      const seen = [];
      const fetchRecord = async () => {
        const reply = replies[seen.length];
        seen.push(reply);
        if (reply instanceof Error) throw reply;
        return reply ?? { ok: true, json: async () => run };
      };
      return { seen, result: githubRecord('fixture-read', 'acme/widget-host', '73', fetchRecord) };
    };
    for (const replies of [
      [refused(403, { 'retry-after': '0' }), refused(502), new Error('socket hang up')],
      [refused(429, { 'x-ratelimit-remaining': '0', 'x-ratelimit-reset': '1' })],
      [refused(403, { 'x-ratelimit-remaining': '4000' }, secondary)],
    ]) {
      const transient = read(replies);
      assert.equal((await transient.result).id, 73);
      assert.equal(transient.seen.length, replies.length + 1, 'each refusal is retried, then the read measures');
    }
    for (const status of [401, 403, 404]) {
      const denied = read([refused(status, { 'x-ratelimit-remaining': '4000' })]);
      const error = await denied.result.then(() => assert.fail('a denial must reject'), failure => failure);
      assert.equal(denied.seen.length, 1, `a ${status} denial is not retried`);
      assert.equal(refusal(error, 'fallback').line,
        `GITHUB_RECORDS reason=run_read_refused status=${status} ratelimit_remaining=4000 attempts=1`);
    }
    const exhausted = read([refused(503), refused(503), refused(503), refused(503), refused(503)]);
    await assert.rejects(exhausted.result, /run_read_refused/);
    assert.equal(exhausted.seen.length, readRetry.attempts, 'retries stop at the bound');
    const distant = read([refused(403, { 'x-ratelimit-remaining': '0', 'x-ratelimit-reset': '4102444800' })]);
    await assert.rejects(distant.result, /run_read_refused/);
    assert.equal(distant.seen.length, 1, 'a reset beyond the wait bound is not slept on');
  } finally {
    readRetry.backoffMs = backoff;
  }
});

test('a known archive that stays absent stops at the read bound', async () => {
  const bytes=Buffer.from('known archive');
  const artifact={id:501,name:'measured',expired:false,size_in_bytes:bytes.length,
    workflow_run:{id:42,head_sha:headSha},
    digest:`sha256:${createHash('sha256').update(bytes).digest('hex')}`};
  const identity={runId:'42',headSha:headSha,name:'measured',filename:'candidate-manifest.json'};
  const previous=readRetry.backoffMs;
  readRetry.backoffMs=0;
  try{
    let reads=0;
    const error=await githubArtifactJson('fixture',repository,artifact,identity,
      async()=>{reads++;return new Response(null,{status:404});}).then(
        ()=>assert.fail('permanent absence cannot authorize an archive'),error=>error);
    assert.equal(reads,readRetry.attempts);
    assert.match(refusal(error,'fallback').line,/artifact_read_refused status=404 attempts=4/);
  }finally{readRetry.backoffMs=previous;}
});

test('missing authenticated API records are unknown, while a nonempty reading is returned', async () => {
  const response = record => async () => ({ ok: true, json: async () => record });
  assert.deepEqual(await githubRecord('fixture-token', repository, '42', response(run)), run);
  for (const record of [null, {}, { ...run, id: 43 }, { ...run, run_attempt: undefined }]) {
    await assert.rejects(githubRecord('fixture-token', repository, '42', response(record)), /run_read_unmeasured/);
  }
  await assert.rejects(githubRecord('', repository, '42', response(run)), /read_authority_or_identity_missing/);
  await assert.rejects(githubRecord('fixture-token', repository, '42', async () => ({ ok: false })), /run_read_refused/);
});

test('run and job censuses read one exact selection and refuse any other', async () => {
  const requested = [];
  const census = field => async url => {
    requested.push(url);
    return { ok: true, json: async () => ({ total_count: 1, [field]: [{ id: 7 }] }) };
  };
  assert.deepEqual(await githubWorkflowRuns('fixture', repository, 'promote-release.yml', { head_sha: headSha },
    census('workflow_runs')), [{ id: 7 }]);
  assert.deepEqual(await githubRunJobs('fixture', repository, '42', 2, census('jobs')), [{ id: 7 }]);
  assert.deepEqual(requested, [
    `https://api.github.com/repos/${repository}/actions/workflows/promote-release.yml/runs?head_sha=${headSha}&per_page=100&page=1`,
    `https://api.github.com/repos/${repository}/actions/runs/42/attempts/2/jobs?per_page=100&page=1`,
  ]);
  for (const selection of [null, { status: 'in_progress' }, { head_sha: 'main' }, { created: '2026-10-30' }]) {
    await assert.rejects(githubWorkflowRuns('fixture', repository, 'promote-release.yml', selection,
      census('workflow_runs')), /workflow_discovery_identity_invalid/);
  }
  await assert.rejects(githubRunJobs('fixture', repository, '42', 0, census('jobs')), /run_identity_invalid/);
  assert.equal(requested.length, 2, 'an invalid selection reaches no endpoint');
});

test('an artifact is returned only as the exact bytes and identity requested', async () => {
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'harn-records-'));
  try {
    const expected = { runId: '42', headSha, name: 'measured', filename: 'candidate-manifest.json' };
    const { archive, metadata } = archiveJson(scratch, expected.filename, { measured: true },
      { id: 501, name: expected.name, workflow_run: { id: 42, head_sha: headSha } });
    const serve = async () => new Response(fs.readFileSync(archive));
    assert.deepEqual(await githubArtifactJson('fixture', repository, metadata, expected, serve), { measured: true });
    for (const change of [{ expired: true }, { name: 'other' }, { workflow_run: { id: 43, head_sha: headSha } },
      { workflow_run: { id: 42, head_sha: 'b'.repeat(40) } }, { size_in_bytes: 65_537 }]) {
      await assert.rejects(githubArtifactJson('fixture', repository, { ...metadata, ...change }, expected, serve),
        /artifact_identity_unproven/);
    }
    await assert.rejects(githubArtifactJson('fixture', repository, { ...metadata, digest: `sha256:${'0'.repeat(64)}` },
      expected, serve), /artifact_digest_mismatch/);
    await assert.rejects(githubArtifactJson('fixture', repository, metadata, { ...expected, filename: 'other.json' }, serve),
      /artifact_read_identity_invalid/);
    const swapped = archiveJson(scratch, 'dependency-security-proof.json', {}, metadata);
    await assert.rejects(githubArtifactJson('fixture', repository, { ...metadata, ...swapped.metadata }, expected,
      async () => new Response(fs.readFileSync(swapped.archive))), /artifact_archive_invalid/);
  } finally {
    fs.rmSync(scratch, { recursive: true, force: true });
  }
});
