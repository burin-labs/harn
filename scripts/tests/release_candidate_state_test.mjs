import assert from 'node:assert/strict';
import test from 'node:test';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {execFileSync,spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import {createHash} from 'node:crypto';
import {successfulCandidate,ghRead} from '../lib/release-candidate-state.mjs';
import {archiveJson} from './fixtures/artifact_archive.mjs';

const source='a'.repeat(40);
const repository='burin-labs/harn';
const producer={id:42,run_attempt:1,head_sha:source,head_branch:'main',event:'push',
  path:'.github/workflows/build-release-binaries.yml',status:'completed',conclusion:'failure',
  repository:{full_name:repository},head_repository:{full_name:repository}};

function fixture(changes={}){
  const scratch=fs.mkdtempSync(path.join(os.tmpdir(),'harn-candidate-state-'));
  const {archive,metadata:artifact}=archiveJson(scratch,'candidate-manifest.json',
    {schemaVersion:'burin-labs.candidate_manifest.v1',repository,sourceCommit:source,runId:'42',runAttempt:'1'},
    {id:502,name:`candidate-manifest-${source}`,workflow_run:{id:42,head_sha:source}});
  const calls=[],rows=changes.producers??[producer];
  const read=async(url)=>{
    const endpoint=new URL(url),route=endpoint.pathname;
    calls.push(route+endpoint.search);
    if(route.endsWith('/502/zip'))return new Response(fs.readFileSync(archive));
    let value;
    if(route.includes('/workflows/build-release-binaries.yml/runs')){
      const page=Number(endpoint.searchParams.get('page'));
      value={total_count:rows.length,...changes.producerTotal,workflow_runs:rows.slice((page-1)*100,page*100)};
    }else if(route.endsWith('/42/artifacts'))value={total_count:1,artifacts:[artifact]};
    else if(/\/runs\/42(?:\/attempts\/1)?$/.test(route))value=rows.find(item=>item.id===42);
    else throw Error(`Unexpected fixture route ${route}`);
    return new Response(JSON.stringify(value));
  };
  return {read,calls,close:()=>fs.rmSync(scratch,{recursive:true,force:true})};
}
test('ordinary selector remains success-only and measures complete source inventory',async()=>{
  for(const conclusion of ['failure','startup_failure','success']){
    const data=fixture({producers:[{...producer,conclusion}]});
    try{assert.equal(await successfulCandidate('public',repository,source,data.read),conclusion==='success'?'42':'');}
    finally{data.close();}
  }
  const data=fixture({producerTotal:{total_count:2}});
  try{await assert.rejects(successfulCandidate('public',repository,source,data.read),/census_unmeasured/);}
  finally{data.close();}
  const late=fixture({producers:[...Array.from({length:100},(_,index)=>({...producer,id:index+1000})),
    {...producer,conclusion:'success'}]});
  try{
    assert.equal(await successfulCandidate('public',repository,source,late.read),'42');
    assert.ok(late.calls.some(call=>call.includes('page=2')));
  }finally{late.close();}
});
test('gh read transport preserves ZIP bytes and refuses mutation',async()=>{
  const scratch=fs.mkdtempSync(path.join(os.tmpdir(),'harn-gh-bytes-'));
  const previous=process.env.PATH;
  try{
    fs.writeFileSync(path.join(scratch,'gh'),'#!/usr/bin/env node\nprocess.stdout.write(Buffer.from([0,255,128,65]));\n',{mode:0o700});
    process.env.PATH=`${scratch}:${previous}`;
    const response=await ghRead('https://api.github.com/repos/acme/test/actions/artifacts/1/zip');
    assert.deepEqual(Buffer.from(await response.arrayBuffer()),Buffer.from([0,255,128,65]));
    await assert.rejects(ghRead('https://api.github.com/repos/acme/test',{method:'POST'}),/read_endpoint_invalid/);
  }finally{process.env.PATH=previous;fs.rmSync(scratch,{recursive:true,force:true});}
});
test('unbound run and artifact CLI selectors cannot be used for release decisions',()=>{
  const reader=fileURLToPath(new URL('../lib/release-candidate-state.mjs',import.meta.url));
  for(const operation of ['successful-main-runs','artifacts']){
    const result=spawnSync(process.execPath,[reader,operation,repository,source],{encoding:'utf8'});
    assert.notEqual(result.status,0);
    assert.match(result.stderr,/operation_invalid/);
  }
});
test('actual source reuse measures run and artifact page two and refuses either partial inventory',()=>{
  const scratch=fs.mkdtempSync(path.join(os.tmpdir(),'harn-source-reuse-'));
  try{
    const runs=[...Array.from({length:100},(_,index)=>({...producer,id:1000+index})),
      {...producer,conclusion:'success'}];
    const record=path.join(scratch,'fixture.json'),calls=path.join(scratch,'calls');
    const available=[...Array.from({length:100},(_,index)=>`other-${index}`),
      'harn-a','harn-b',`candidate-manifest-${source}`,'harn-release-files']
      .map((name,index)=>({id:index+1,name,expired:false,size_in_bytes:1,
        digest:`sha256:${'d'.repeat(64)}`,workflow_run:{id:42,head_sha:source}}));
    const manifest={schemaVersion:'burin-labs.candidate_manifest.v1',repository,sourceCommit:source,
      runId:'42',runAttempt:'1',artifacts:['a','b'].map(target=>({kind:'archive',target,
        artifact:`harn-${target}`,sha256:'d'.repeat(64)}))};
    manifest.artifacts.push({kind:'notes',artifact:'harn-release-files',sha256:'e'.repeat(64)});
    const entry=available.find(item=>item.name===`candidate-manifest-${source}`);
    const {archive,metadata:measured}=archiveJson(scratch,'candidate-manifest.json',manifest,entry);
    const bytes=fs.readFileSync(archive);
    Object.assign(entry,measured);
    fs.writeFileSync(record,JSON.stringify({runs,available,partial:false}));
    fs.writeFileSync(path.join(scratch,'gh'),`#!/usr/bin/env node
import fs from 'node:fs';
const endpoint=new URL('https://api.github.com/'+process.argv[3]);
const data=JSON.parse(fs.readFileSync(process.env.FIXTURE,'utf8'));
fs.appendFileSync(process.env.CALLS,endpoint.pathname+endpoint.search+'\\n');
if(endpoint.pathname.includes('/workflows/')){
  const page=Number(endpoint.searchParams.get('page'));
  console.log(JSON.stringify({total_count:data.runs.length+(data.partial?1:0),workflow_runs:data.runs.slice((page-1)*100,page*100)}));
}else if(endpoint.pathname.endsWith('/runs/42')){
  console.log(JSON.stringify(data.runs.at(-1)));
}else if(endpoint.pathname.endsWith('/runs/42/attempts/1')){
  console.log(JSON.stringify(data.runs.at(-1)));
}else if(endpoint.pathname.endsWith('/attempts/1/jobs')){
  const jobs=['Build a','Build b','Assemble candidate manifest'].map((name,index)=>({id:500+index,name,
    run_id:42,run_attempt:1,head_sha:'${source}',status:'completed',conclusion:'success'}));
  console.log(JSON.stringify({total_count:jobs.length,jobs}));
}else if(endpoint.pathname.endsWith('/artifacts/103/zip')){
  process.stdout.write(fs.readFileSync(process.env.MANIFEST_ZIP));
}else if(endpoint.pathname.endsWith('/artifacts')){
  const page=Number(endpoint.searchParams.get('page'));
  console.log(JSON.stringify({total_count:data.available.length+(data.partialArtifacts?1:0),artifacts:data.available.slice((page-1)*100,page*100)}));
}else process.exit(1);
`,{mode:0o700});
    const script=path.join(scratch,'reuse.sh');
    fs.writeFileSync(script,`#!/usr/bin/env bash\nset -euo pipefail\nsource '${fileURLToPath(new URL('../lib/release_candidate_run.sh',import.meta.url))}'\nsource_candidate_live_run_id burin-labs/harn '${source}' '[{"target":"a"},{"target":"b"}]'\n`);
    const options={encoding:'utf8',env:{...process.env,PATH:`${scratch}:${process.env.PATH}`,
      FIXTURE:record,CALLS:calls,MANIFEST_ZIP:archive,GH_TOKEN:'fixture-read'}};
    const admitted=spawnSync('bash',[script],options);
    assert.equal(admitted.status,0,admitted.stderr);
    assert.equal(admitted.stdout.trim(),'42');
    assert.match(fs.readFileSync(calls,'utf8'),/page=2/);
    assert.match(fs.readFileSync(calls,'utf8'),/\/runs\/42\/artifacts\?per_page=100&page=2/);
    fs.writeFileSync(record,JSON.stringify({runs,available,partial:true}));
    const partial=spawnSync('bash',[script],options);
    assert.equal(partial.status,1);
    assert.equal(partial.stdout,'');
    assert.match(partial.stderr,/census_unmeasured/);
    fs.writeFileSync(record,JSON.stringify({runs,available,partial:false,partialArtifacts:true}));
    const partialArtifacts=spawnSync('bash',[script],options);
    assert.equal(partialArtifacts.status,1);
    assert.equal(partialArtifacts.stdout,'');
    assert.match(partialArtifacts.stderr,/census_unmeasured/);
    fs.writeFileSync(record,JSON.stringify({runs:runs.map(row=>({...row,head_branch:undefined})),available}));
    const unmeasuredBranch=spawnSync('bash',[script],options);
    assert.equal(unmeasuredBranch.status,1);
    assert.equal(unmeasuredBranch.stdout,'');
    assert.match(unmeasuredBranch.stderr,/source_census_unmeasured/);
  }finally{fs.rmSync(scratch,{recursive:true,force:true});}
});

test('source reuse binds a complete artifact census to one settled producer attempt',()=>{
  const scratch=fs.mkdtempSync(path.join(os.tmpdir(),'harn-source-reuse-attempt-'));
  try{
    const calls=path.join(scratch,'calls');
    fs.writeFileSync(path.join(scratch,'gh'),`#!/usr/bin/env node
import fs from 'node:fs';
const endpoint=new URL('https://api.github.com/'+process.argv[3]);
const previous=fs.existsSync(process.env.CALLS)?fs.readFileSync(process.env.CALLS,'utf8'):'';
fs.appendFileSync(process.env.CALLS,endpoint.pathname+endpoint.search+'\\n');
const source='${source}';
const listed={id:42,run_attempt:1,event:process.env.SCENARIO==='scheduled'?'schedule':'push',
  head_branch:'main',head_sha:source,status:'completed',conclusion:'success',
  path:'.github/workflows/build-release-binaries.yml',repository:{full_name:'burin-labs/harn'},
  head_repository:{full_name:'burin-labs/harn'}};
if(endpoint.pathname.includes('/workflows/')) console.log(JSON.stringify({total_count:1,workflow_runs:[listed]}));
else if(endpoint.pathname.endsWith('/artifacts')) {
  const names=['harn-a','candidate-manifest-'+source,'harn-release-files'];
  const artifacts=names.map((name,index)=>({id:100+index,name,expired:false,size_in_bytes:100,
    digest:'sha256:'+'d'.repeat(64),workflow_run:{id:42,head_sha:source}}));
  artifacts[1].digest=process.env.MANIFEST_DIGEST;
  artifacts[1].size_in_bytes=Number(process.env.MANIFEST_SIZE);
  if(process.env.SCENARIO==='duplicate') artifacts.push({...artifacts[0],id:103});
  if(process.env.SCENARIO==='foreign') artifacts[0].workflow_run.id=99;
  if(process.env.SCENARIO==='changed_artifact'&&previous.includes('/runs/42/artifacts?')) artifacts[0].id=104;
  console.log(JSON.stringify({total_count:artifacts.length+(process.env.SCENARIO==='partial'?1:0),artifacts}));
} else if(endpoint.pathname.endsWith('/artifacts/101/zip')) {
  process.stdout.write(fs.readFileSync(process.env.MANIFEST_ZIP));
} else if(endpoint.pathname.endsWith('/attempts/1/jobs')) {
  const jobs=['Build a','Assemble candidate manifest'].map((name,index)=>({id:500+index,name,run_id:42,
    run_attempt:1,head_sha:source,status:'completed',conclusion:'success'}));
  if(process.env.SCENARIO==='missing_job') jobs.pop();
  if(process.env.SCENARIO==='duplicate_job') jobs.push({...jobs[0],id:503,conclusion:'failure'});
  console.log(JSON.stringify({total_count:jobs.length,jobs}));
} else if(endpoint.pathname.endsWith('/runs/42/attempts/1')) {
  console.log(JSON.stringify(process.env.SCENARIO==='attempt_mismatch'?{...listed,conclusion:'failure'}:listed));
} else if(endpoint.pathname.endsWith('/runs/42')) {
  const changed=process.env.SCENARIO==='early_change'||
    (process.env.SCENARIO==='late_change'&&previous.includes('/runs/42\\n'));
  console.log(JSON.stringify(changed?{...listed,run_attempt:2,status:'in_progress',conclusion:null}:listed));
} else process.exit(1);
`,{mode:0o700});
    const entry=path.join(scratch,'reuse.sh');
    fs.writeFileSync(entry,`#!/usr/bin/env bash\nset -euo pipefail\nsource '${fileURLToPath(new URL('../lib/release_candidate_run.sh',import.meta.url))}'\nsource_candidate_live_run_id burin-labs/harn '${source}' '[{"target":"a"}]'\n`);
    for(const scenario of ['good','scheduled','early_change','late_change','duplicate','foreign','partial','missing_job',
      'manifest_attempt','manifest_source','attempt_mismatch','extra_archive','duplicate_job','changed_artifact']){
      fs.writeFileSync(calls,'');
      const manifest={schemaVersion:'burin-labs.candidate_manifest.v1',repository,sourceCommit:source,
        runId:'42',runAttempt:scenario==='manifest_attempt'?'2':'1',artifacts:[
          {kind:'archive',target:'a',artifact:'harn-a',sha256:'d'.repeat(64)},
          {kind:'notes',artifact:'harn-release-files',sha256:'e'.repeat(64)}]};
      if(scenario==='manifest_source')manifest.sourceCommit='f'.repeat(40);
      if(scenario==='extra_archive')manifest.artifacts.push({kind:'archive',target:'a',artifact:'other',sha256:'d'.repeat(64)});
      const archive=path.join(scratch,'manifest.zip');
      fs.writeFileSync(path.join(scratch,'candidate-manifest.json'),JSON.stringify(manifest));
      fs.rmSync(archive,{force:true});
      execFileSync('zip',['-q','-X',archive,'candidate-manifest.json'],{cwd:scratch});
      const bytes=fs.readFileSync(archive);
      const result=spawnSync('bash',[entry],{encoding:'utf8',env:{...process.env,PATH:`${scratch}:${process.env.PATH}`,
        CALLS:calls,SCENARIO:scenario,GH_TOKEN:'fixture-read',MANIFEST_ZIP:archive,
        MANIFEST_SIZE:String(bytes.length),MANIFEST_DIGEST:`sha256:${createHash('sha256').update(bytes).digest('hex')}`}});
      if(scenario==='good'||scenario==='scheduled'){
        assert.equal(result.status,0,result.stderr);
        assert.equal(result.stdout.trim(),'42');
      }else{
        assert.notEqual(result.status,0,`${scenario} must refuse rather than schedule a new build`);
        assert.equal(result.stdout.trim(),'');
      }
      if(['good','early_change','late_change','partial','manifest_attempt','manifest_source',
        'attempt_mismatch','changed_artifact'].includes(scenario)){
        fs.writeFileSync(calls,'');
        const reader=fileURLToPath(new URL('../lib/release-candidate-state.mjs',import.meta.url));
        const identity=spawnSync(process.execPath,[reader,'producer-identity',repository,'42',source],{
          encoding:'utf8',env:{...process.env,PATH:`${scratch}:${process.env.PATH}`,CALLS:calls,
            SCENARIO:scenario,GH_TOKEN:'fixture-read',MANIFEST_ZIP:archive,MANIFEST_SIZE:String(bytes.length),
            MANIFEST_DIGEST:`sha256:${createHash('sha256').update(bytes).digest('hex')}`}});
        if(scenario==='good'){
          assert.equal(identity.status,0,identity.stderr);
          assert.deepEqual(JSON.parse(identity.stdout),{producer_attempt:1,manifest_id:101,
            manifest_digest:`sha256:${createHash('sha256').update(bytes).digest('hex')}`});
        }else{
          assert.notEqual(identity.status,0,`${scenario} must refuse an unproved producer identity`);
          assert.equal(identity.stdout,'');
        }
      }
    }
  }finally{fs.rmSync(scratch,{recursive:true,force:true});}
});

test('workflow identity projection rejects partial or malformed tuples',()=>{
  const scratch=fs.mkdtempSync(path.join(os.tmpdir(),'harn-producer-output-'));
  try{
    const output=path.join(scratch,'outputs');
    const library=fileURLToPath(new URL('../lib/release_candidate_run.sh',import.meta.url));
    const script=path.join(scratch,'projection.sh');
    fs.writeFileSync(script,`#!/usr/bin/env bash\nset -euo pipefail\nsource '${library}'\nrelease_write_producer_identity burin-labs/harn 42 '${source}'\n`);
    fs.writeFileSync(path.join(scratch,'node'),'#!/usr/bin/env bash\nset -euo pipefail\n'
      +'[[ "$1" == */release-candidate-state.mjs && "${*:2}" == "producer-identity burin-labs/harn 42 $SOURCE" ]]\n'
      +'printf "%s" "$IDENTITY"\nexit "${READER_EXIT:-0}"\n',{mode:0o700});
    const valid={producer_attempt:1,manifest_id:100,manifest_digest:`sha256:${'a'.repeat(64)}`};
    for(const identity of [valid,{...valid,producer_attempt:0},{...valid,manifest_id:null},
      {...valid,manifest_digest:'sha256:bad'},{producer_attempt:1,manifest_id:100},undefined,'unread']){
      fs.writeFileSync(output,'');
      const result=spawnSync('bash',[script],{encoding:'utf8',env:{...process.env,PATH:`${scratch}:${process.env.PATH}`,
        SOURCE:source,GITHUB_OUTPUT:output,READER_EXIT:identity==='unread'?'1':'0',
        IDENTITY:identity===undefined?'':JSON.stringify(identity==='unread'?valid:identity)}});
      if(identity===valid){
        assert.equal(result.status,0,result.stderr);
        assert.equal(fs.readFileSync(output,'utf8'),`expected_attempt=1\nexpected_manifest_id=100\nexpected_manifest_digest=${valid.manifest_digest}\n`);
      }else{
        assert.notEqual(result.status,0);
        assert.equal(fs.readFileSync(output,'utf8'),'');
      }
    }
  }finally{fs.rmSync(scratch,{recursive:true,force:true});}
});
