// Offline comparison against the actual pinned upstream scheduler. Node 24+.
// Outer process transpiles TypeScript before starting timing/RSS worker processes.
import { stripTypeScriptTypes } from 'node:module';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { resolve, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

const bin = process.argv[2];
const reps = Number(process.argv[3] || 7);
const width = Number(process.argv[4] || 4);
if (!bin || !Number.isInteger(reps) || reps < 1 || reps > 101 ||
    !Number.isInteger(width) || width < 1 || width > 6) {
  throw new Error('Usage: node benchmark-upstream.mjs PATH_TO_RUST_BENCH [samples=7] [width=4]');
}
const baseline = fileURLToPath(new URL('../../../src/lib/telegram/', import.meta.url));
const temp = mkdtempSync(join(tmpdir(), 'retd-upstream-benchmark-'));
function pinned(file, sha) {
  const bytes = readFileSync(join(baseline, file));
  if (createHash('sha256').update(bytes).digest('hex') !== sha) {
    throw new Error('Baseline differs from teledrive 4b381a3: ' + file);
  }
  return stripTypeScriptTypes(bytes.toString('utf8'), {mode: 'transform'});
}
function write(path, contents) { writeFileSync(join(temp, path), contents); }
function run(program, args) {
  const child = spawnSync(program,args,{encoding:'utf8',timeout:90_000});
  if (child.status !== 0) throw new Error(String(child.error || child.stderr || child.signal));
  return child.stdout.trim();
}
function med(rows, metric) {
  const nums=rows.map(r=>r[metric]).sort((a,b)=>a-b);
  return (nums[Math.floor((nums.length-1)/2)]+nums[Math.floor(nums.length/2)])/2;
}
try {
  write('grams.mjs', `
    export const Api={upload:{GetFile:class {constructor(x){Object.assign(this,x);}},FileCdnRedirect:class {}}};
    export const errors={FileMigrateError:class extends Error{}};
    export const utils={getFileInfo: media=>media};
  `);
  write('big.mjs', 'export default BigInt;');
  write('logger.mjs', 'export const logger={};');
  write('rateLimit.mjs',pinned('rateLimit.ts','292094f766ea3ff5b41f5e6208c5f22911885f5ae8f27c6bbd90017baf1e6957')
    .replaceAll('"@/lib/logger"', '"./logger.mjs"'));
  write('pipelined.mjs',pinned('pipelinedDownload.ts','17c04228e224d9ccd204c60e0e2f262ecf1ce992f810d5356901285124a4641b')
    .replaceAll('"big-integer"','"./big.mjs"').replaceAll('"telegram"','"./grams.mjs"')
    .replaceAll('"./rateLimit"','"./rateLimit.mjs"'));
  write('worker.mjs',`
    import {readFileSync} from 'node:fs';
    import {iteratePipelinedDownloadParts} from './pipelined.mjs';
    const width=Number(process.argv[2]), size=64*1024*1024, chunk=512*1024;
    const media={dcId:1,location:{},size};
    const client={
      getSender:async()=>null,
      invokeWithSender:async({offset,limit})=>{
        await new Promise(ok=>setTimeout(ok,3));
        const p=Number(offset);
        return {bytes:new Uint8Array(Math.min(limit,size-p)).fill(Math.floor(p/chunk)%251)};
      }
    };
    let bytes=0,sum=0;
    const start=performance.now();
    for await(const b of iteratePipelinedDownloadParts({client,media,fileSize:size,requestSize:chunk,concurrency:width})) {
      bytes+=b.length;
      for(let i=0;i<b.length;i++)sum+=b[i];
    }
    const elapsed=performance.now()-start;
    if(bytes!==size || sum!==chunk*127*128/2) throw new Error('unexpected contents');
    const rss=Number(readFileSync('/proc/self/status','utf8').match(/^VmHWM:\\s*(\\d+)/m)[1]);
    console.log(JSON.stringify({ms:elapsed,rss,bytes,sum}));
  `);
  const results={upstream:[],rust:[]};
  const rustPath=resolve(bin);
  for(let i=0;i<reps;i++){
    for(const kind of (i%2 ? ['rust','upstream'] : ['upstream','rust'])){
      let row;
      if(kind==='upstream'){row=JSON.parse(run(process.execPath,[join(temp,'worker.mjs'),String(width)]));}
      else {
        const output=run(rustPath,[String(width)]);
        function field(key){ const match=output.match(new RegExp(key+'=([0-9.]+)')); if(!match)throw new Error(output); return Number(match[1]); }
        row={ms:field('elapsed_ms'),rss:field('peak_rss_kib'),bytes:field('bytes'),sum:field('checksum')};
      }
      if(row.bytes!==67108864 || row.sum!==4261412864 || !(row.ms>0 && row.rss>0)) throw new Error(JSON.stringify(row));
      results[kind].push(row);
      console.log(kind+' '+JSON.stringify(row));
    }
  }
  for(const [kind,rows] of Object.entries(results)){
    const ms=med(rows,'ms');
    console.log(kind+' median '+JSON.stringify({samples:rows.length,width,ms,MiB_s:64/(ms/1000),peak_rss_kib:med(rows,'rss')}));
  }
} finally {rmSync(temp,{recursive:true,force:true});}
