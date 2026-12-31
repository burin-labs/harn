import {execFile} from 'node:child_process';
import {realpathSync} from 'node:fs';
import {pathToFileURL} from 'node:url';
import {
  conclusionIsKnown, githubArtifactCensus, githubArtifactJson, githubRecord, githubRunJobs,
  githubWorkflowRuns, refusal, refuse, runIsLive,
} from './github-actions-records.mjs';

const shaPattern=/^[0-9a-f]{40}$/;
const cliAuthority='gh-cli-authenticated-read';
function sourceRuns(rows,source){
  if(rows.some(row=>row.head_sha!==source||typeof row.event!=='string'||!row.event
    ||typeof row.head_branch!=='string'||!row.head_branch
    ||!Number.isSafeInteger(row.run_attempt)||row.run_attempt<1
    ||!(runIsLive(row.status)&&row.conclusion===null
      ||row.status==='completed'&&conclusionIsKnown(row.conclusion)))) refuse('source_census_unmeasured');
  return rows;
}
async function candidates(token,repository,source,fetchRecord){
  if(!shaPattern.test(source)) refuse('source_identity_invalid');
  return sourceRuns(await githubWorkflowRuns(token,repository,'build-release-binaries.yml',
    {head_sha:source},fetchRecord),source);
}
/** The general selector remains success-only; all pages must be measured. */
export async function successfulCandidateRuns(token,repository,source,fetchRecord=fetch){
  return (await candidates(token,repository,source,fetchRecord))
    .filter(run=>run.status==='completed'&&run.conclusion==='success');
}

// One settled run and its complete artifact inventory form the shared boundary
// for scheduling reuse and for publication.
async function settledProducer(token,repository,runId,source,fetchRecord,expected=null){
  const run=await githubRecord(token,repository,runId,fetchRecord);
  const matches=value=>String(value.id)===runId&&value.head_sha===source
    &&value.run_attempt===run.run_attempt&&value.status==='completed'&&value.conclusion==='success'
    &&value.event===run.event&&value.head_branch===run.head_branch
    &&value.path==='.github/workflows/build-release-binaries.yml'
    &&value.repository?.full_name===repository&&value.head_repository?.full_name===repository
    &&['push','schedule','workflow_dispatch','merge_group'].includes(value.event);
  if(!matches(run)||expected&&!matches(expected))refuse('source_candidate_attempt_changed');
  const attempt=await githubRecord(token,repository,runId,fetchRecord,run.run_attempt);
  if(!matches(attempt))refuse('source_candidate_attempt_unmeasured');
  const artifacts=await githubArtifactCensus(token,repository,runId,fetchRecord);
  const identity=rows=>JSON.stringify(rows.map(artifact=>({id:artifact.id,name:artifact.name,
    expired:artifact.expired,size:artifact.size_in_bytes,digest:artifact.digest,
    run:artifact.workflow_run?.id,head:artifact.workflow_run?.head_sha})).sort((a,b)=>a.id-b.id));
  return {run,artifacts,async recheck(){
    if(!matches(await githubRecord(token,repository,runId,fetchRecord)))refuse('source_candidate_attempt_changed');
    const after=await githubArtifactCensus(token,repository,runId,fetchRecord);
    if(identity(after)!==identity(artifacts))refuse('source_candidate_artifacts_changed');
    if(!matches(await githubRecord(token,repository,runId,fetchRecord)))refuse('source_candidate_attempt_changed');
  }};
}

function measuredArtifact(artifacts,name,runId,source){
  const matches=artifacts.filter(artifact=>artifact.name===name);
  const artifact=matches[0];
  if(matches.length!==1||!Number.isSafeInteger(artifact.id)||artifact.id<1
    ||artifact.expired!==false||!Number.isSafeInteger(artifact.size_in_bytes)||artifact.size_in_bytes<1
    ||!/^sha256:[0-9a-f]{64}$/.test(artifact.digest)
    ||String(artifact.workflow_run?.id)!==runId||artifact.workflow_run?.head_sha!==source){
    refuse('source_candidate_artifacts_unmeasured');
  }
  return artifact;
}

async function candidateManifest(token,repository,runId,source,snapshot,fetchRecord){
  const name=`candidate-manifest-${source}`;
  const artifact=measuredArtifact(snapshot.artifacts,name,runId,source);
  const manifest=await githubArtifactJson(token,repository,artifact,{runId,headSha:source,
    name,filename:'candidate-manifest.json'},fetchRecord);
  if(manifest?.schemaVersion!=='burin-labs.candidate_manifest.v1'||manifest.repository!==repository
    ||manifest.sourceCommit!==source||manifest.runId!==runId
    ||manifest.runAttempt!==String(snapshot.run.run_attempt))refuse('source_candidate_manifest_unmeasured');
  return {artifact,manifest};
}

/** Capture the exact completed producer that publication must reproduce. */
export async function qualifiedProducerIdentity(token,repository,runId,source,fetchRecord=fetch){
  if(!shaPattern.test(source))refuse('source_identity_invalid');
  const snapshot=await settledProducer(token,repository,runId,source,fetchRecord);
  if(snapshot.run.head_branch!=='main')refuse('source_candidate_identity_unmeasured');
  const {artifact}=await candidateManifest(token,repository,runId,source,snapshot,fetchRecord);
  await snapshot.recheck();
  return {producer_attempt:snapshot.run.run_attempt,manifest_id:artifact.id,manifest_digest:artifact.digest};
}

/** Source reuse is a decision about one settled producer attempt, not a run ID. */
export async function reusableSourceCandidate(token,repository,source,targets,fetchRecord=fetch){
  if(!Array.isArray(targets)||targets.length===0||new Set(targets).size!==targets.length
    ||targets.some(target=>typeof target!=='string'||!/^[a-z0-9_-]+$/.test(target))){
    refuse('source_candidate_targets_unmeasured');
  }
  const names=[...targets.map(target=>`harn-${target}`),`candidate-manifest-${source}`,'harn-release-files'];
  const requiredJobs=[...targets.map(target=>`Build ${target}`),'Assemble candidate manifest'];
  for(const listed of await successfulCandidateRuns(token,repository,source,fetchRecord)){
    if(listed.head_branch!=='main')continue;
    const runId=String(listed.id);
    const snapshot=await settledProducer(token,repository,runId,source,fetchRecord,listed);
    if(snapshot.run.head_branch!=='main'||snapshot.run.event!==listed.event){
      refuse('source_candidate_identity_unmeasured');
    }
    const {artifacts}=snapshot;
    const selected=names.map(name=>artifacts.filter(artifact=>artifact.name===name));
    if(selected.every(group=>group.length===0)){
      await snapshot.recheck();
      continue;
    }
    const jobs=await githubRunJobs(token,repository,runId,listed.run_attempt,fetchRecord);
    if(jobs.length===0||requiredJobs.some(name=>{
      const matches=jobs.filter(job=>job.name===name);
      return matches.length!==1||String(matches[0].run_id)!==runId
        ||matches[0].run_attempt!==listed.run_attempt||matches[0].head_sha!==source
        ||matches[0].status!=='completed'||matches[0].conclusion!=='success';
    })){
      refuse('source_candidate_jobs_unmeasured');
    }
    for(const name of names)measuredArtifact(artifacts,name,runId,source);
    const {manifest}=await candidateManifest(token,repository,runId,source,snapshot,fetchRecord);
    if(!Array.isArray(manifest.artifacts)
      ||manifest.artifacts.filter(artifact=>artifact.kind==='archive').length!==targets.length
      ||targets.some(target=>manifest.artifacts.filter(artifact=>
        artifact.kind==='archive'&&artifact.target===target&&artifact.artifact===`harn-${target}`
        &&/^[0-9a-f]{64}$/.test(artifact.sha256)).length!==1)
      ||!manifest.artifacts.some(artifact=>artifact.artifact==='harn-release-files'
        &&/^[0-9a-f]{64}$/.test(artifact.sha256))){
      refuse('source_candidate_manifest_unmeasured');
    }
    await snapshot.recheck();
    return runId;
  }
  return '';
}

/** The newest successful run holding this commit's candidate, or an empty string. */
export async function successfulCandidate(token,repository,source,fetchRecord=fetch){
  for(const run of await successfulCandidateRuns(token,repository,source,fetchRecord)){
    const runId=String(run.id);
    const snapshot=await settledProducer(token,repository,runId,source,fetchRecord,run);
    if(!snapshot.artifacts.some(artifact=>artifact.name===`candidate-manifest-${source}`)){
      await snapshot.recheck();
      continue;
    }
    await candidateManifest(token,repository,runId,source,snapshot,fetchRecord);
    await snapshot.recheck();
    return runId;
  }
  return '';
}

/** gh owns credentials, host selection, and the existing API budget wrapper. */
export async function ghRead(url,options={}){
  const endpoint=new URL(url);
  if(endpoint.origin!=='https://api.github.com'||options.method&&options.method!=='GET')refuse('read_endpoint_invalid');
  const token=options.headers?.Authorization?.replace(/^Bearer /,'');
  const env={...process.env};
  if(token&&token!==cliAuthority){env.GH_TOKEN=token;delete env.GITHUB_TOKEN;}
  const bytes=await new Promise((resolve,reject)=>{
    execFile('gh',['api',endpoint.pathname.slice(1)+endpoint.search,'--hostname','github.com'],{
      maxBuffer:16*1024*1024,env,encoding:'buffer',signal:options.signal,
    },(error,stdout)=>error?reject(new Error('GITHUB_RECORDS reason=github_read_unmeasured')):resolve(stdout));
  });
  return new Response(bytes,{status:200,headers:{'content-type':endpoint.pathname.endsWith('/zip')
    ?'application/octet-stream':'application/json'}});
}

if(process.argv[1]&&import.meta.url===pathToFileURL(realpathSync(process.argv[1])).href){
  try{
    const [operation,repository,selector]=process.argv.slice(2);
    const token=process.env.GH_TOKEN??process.env.GITHUB_TOKEN??cliAuthority;
    if(operation==='successful')console.log(await successfulCandidate(token,repository,selector,ghRead));
    else if(operation==='source-reuse'){
      const matrix=JSON.parse(process.argv[5]??'null');
      if(!Array.isArray(matrix)||matrix.some(row=>!row||typeof row.target!=='string')){
        refuse('source_candidate_targets_unmeasured');
      }
      console.log(await reusableSourceCandidate(token,repository,selector,matrix.map(row=>row.target),ghRead));
    }
    else if(operation==='producer-identity')console.log(JSON.stringify(await qualifiedProducerIdentity(token,repository,
      selector,process.argv[5],ghRead)));
    else refuse('operation_invalid');
  }catch(error){console.error(refusal(error,'release_state_unmeasured').line);process.exitCode=1;}
}
