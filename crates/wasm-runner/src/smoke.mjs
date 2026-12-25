// Run from crates/wasm-runner after the root scripts/build-wasm.sh build.
// Fixtures are trusted local inputs. No production signature verification here.
import fs from 'node:fs';
import {createHash,randomFillSync} from 'node:crypto';
import {gzipSync,deflateRawSync} from 'node:zlib';
import assert from 'node:assert/strict';
import {DatabaseSync} from 'node:sqlite';
const wasm=fs.readFileSync(process.argv[2]??new URL('../../../target/wasm32-unknown-unknown/wasm-small/fhir_wasm_sqlite_runner.wasm', import.meta.url));
const m=new WebAssembly.Module(wasm);
const imports=WebAssembly.Module.imports(m).map(x=>x.module+'.'+x.name);
console.log({raw:wasm.length,gzip:process.env.SIZE?gzipSync(wasm,{level:9}).length:undefined,imports});
assert.deepEqual(imports.sort(),['env.now_ms','env.random_fill','env.read_at','env.sleep_us','env.tz_offset']);
const dbs=new Map(), mem=(p,n)=>Buffer.from(w.memory.buffer,p,n);
let fault=0;
const w=new WebAssembly.Instance(m,{env:{
 now_ms:()=>BigInt(Date.now()),random_fill:(p,n)=>{randomFillSync(mem(p,n));return 0},sleep_us(){},tz_offset:()=>0,
 read_at(h,o,p,n){const f=dbs.get(h);if(!f||fault===h)return 1;
 return (Buffer.isBuffer(f)?f.copy(mem(p,n),0,Number(o),Number(o)+n):fs.readSync(f,mem(p,n),0,n,o))===n?0:1}
}}).exports;
assert.equal(w.wasm_abi_version(),2);
const last=()=>mem(w.wasm_last_result_ptr(),w.wasm_last_result_len()).toString();
function call(name,args=[],ok=0){
 const free=[];try{
 const a=args.flatMap(x=>{if(typeof x!=='string')return [x];const b=Buffer.from(x),p=w.wasm_alloc(b.length);b.copy(mem(p,b.length));free.push([p,b.length]);return [p,b.length]});
 const r=w['wasm_'+name](...a);assert.equal(r,ok,name+' '+last());return ok?last():JSON.parse(last())
 }finally{for(const x of free)w.wasm_dealloc(...x)}
}
const sct='http://snomed.info/sct',rx='http://www.nlm.nih.gov/research/umls/rxnorm';
const sha=b=>createHash('sha256').update(b).digest();
function edition(h,name,sys,v){
 const path='../editions/'+name+'.db';dbs.set(h,fs.openSync(path,'r'));
 return leaf(h,[sys,v],fs.statSync(path).size,'tx-terminology/1',[])
}
function leaf(h,identity,bytes,format,selectedRids){
 const d=JSON.stringify({schema:'fhir-leaf-descriptor/1',release:'R4',format,identity,bytes,pageBytes:4096});
 return {d,h,identity,bytes,slot:{slot:h,master:h===4,descriptorSha:sha(d).toString('hex'),selectedRids,required:true}}
}
const test=edition(1,'sct-test-20250909',sct,'http://snomed.info/xsct/31000003106/version/20250909');
const us=edition(2,'sct-us-20250901',sct,sct+'/731000124108/version/20250901');
const norm=edition(3,'rxnorm-03022026',rx,'03022026');
const local='http://example.org/CS',vs='http://example.org/VS';
function pkg(h,body){
 const path='src/.smoke-'+process.pid+'.sqlite';
 const db=new DatabaseSync(path);
 try{
 const id=h===4?'hl7.fhir.r4.core':'demo.ig',version='4.0.1';
 db.exec("PRAGMA page_size=4096;PRAGMA user_version=1;CREATE TABLE meta(key,value);INSERT INTO meta VALUES('importer',11),('vs_importer',4);CREATE TABLE manifest(singleton,format,vid,package_json,complete,cs_rev,vs_rev);CREATE TABLE entry(rid INTEGER PRIMARY KEY,file,kind,id,url,version,supplements,content,derivation,identifiers,other,plain_len INTEGER,source_sha,cs_idx,vs_row);CREATE TABLE body(rid INTEGER PRIMARY KEY,raw_deflate)");
 db.prepare("INSERT INTO manifest VALUES(1,'fhir-pkg-leaf/v1',?,?,1,11,4)").run(id+'#'+version,JSON.stringify({name:id,version,fhirVersions:[version],type:'fhir.ig'}));
 const b=Buffer.from(JSON.stringify(body));
 db.prepare("INSERT INTO entry VALUES(1,'r.json',?,'demo',?,'1',NULL,?,NULL,NULL,0,?,?,NULL,NULL)").run(body.resourceType,body.url,body.content??null,b.length,sha(b));
 db.prepare('INSERT INTO body VALUES(1,?)').run(deflateRawSync(b));

 // Exercise both real package readers against their own DDL.
 const schema=(file,name)=>fs.readFileSync('../tx-wt/src/package_store/'+file+'.rs','utf8').split('const '+name+': &str = "')[1].split('";')[0].split(';').slice(1).join(';');
 db.exec(schema('code_systems','PACKAGE_SCHEMA')+schema('value_sets','VALUE_SET_SCHEMA'));
 if (h===4) {
 const {concept,...header}=body;
 db.prepare("INSERT INTO p_header VALUES(1,'r.json',0,1,?,'[]','[]','[]',0)").run(JSON.stringify(header));
 db.prepare('INSERT INTO p_source VALUES(1,?)').run(b.toString());
 db.prepare('INSERT INTO p_node VALUES(1,0,?)').run(JSON.stringify(concept[0]));
 db.exec("UPDATE entry SET cs_idx=1;INSERT INTO p_concept VALUES(1,0,NULL,'001',1);INSERT INTO p_code VALUES(1,'001',0);INSERT INTO p_known VALUES(1,0,NULL,NULL,0,0)");
 } else {
 const {compose,...header}=body;
 db.prepare("INSERT INTO value_set(row,file,url,version,defined,costly,summary,include_systems) VALUES(1,'r.json',?,'1',1,0,0,?)").run(vs,JSON.stringify([[local,null]]));
 db.prepare('INSERT INTO value_set_body VALUES(1,?,?)').run(JSON.stringify(header),b.toString());
 db.exec('UPDATE entry SET vs_row=1');
 }

 const ids=[1];
 if(h===4){
 for(const type of ['Patient','DomainResource','Resource','Element','id','boolean','string','code','BackboneElement','HumanName','Narrative','Meta','Extension','uri']){
 const file='StructureDefinition-'+type+'.json';
 const text=fs.readFileSync('/home/jmandel/.fhir/packages/hl7.fhir.r4.core#4.0.1/package/'+file);
 const sd=JSON.parse(text),rid=ids.length+1;ids.push(rid);
 db.prepare("INSERT INTO entry VALUES(?,?,'StructureDefinition',?,?,?,NULL,NULL,?,NULL,0,?,?,NULL,NULL)").run(rid,file,sd.id,sd.url,sd.version,sd.derivation??null,text.length,sha(text));
 db.prepare('INSERT INTO body VALUES(?,?)').run(rid,deflateRawSync(text));
 }
 }
 db.close();const data=fs.readFileSync(path);dbs.set(h,data);return leaf(h,[id,version],data.length,'fhir-pkg-leaf/v1',ids)
 }finally{fs.unlinkSync(path)}
}
const core=pkg(4,{resourceType:'CodeSystem',status:'active',url:local,version:'1',content:'complete',caseSensitive:true,concept:[{code:'001',display:'One'}]});
const ig=pkg(5,{resourceType:'ValueSet',status:'active',url:vs,version:'1',compose:{include:[{system:local}]}});
function begin(files,extra={}){
 call('mount_begin',[JSON.stringify({schema:'fhir-composite/1',abi:2,release:'R4',slots:files.map(f=>f.slot),roots:[],routes:[],policy:{language:'en-US',systemDefaults:files.filter(f=>f.h<4).map(f=>[...f.identity,f.h])},gaps:[],...extra})])
}
function add(f,ok=0){call('mount_leaf',[f.h,f.h,BigInt(f.bytes),f.d],ok)}
function mount(files,extra){
 const t=performance.now();begin(files,extra);for(const f of files)add(f);
 call('mount_commit');console.log('mount ms',performance.now()-t,call('stats').metrics)
}
function code(sys,c,url=''){
 const t=performance.now(),a=call('validate_code',[url,sys,c,'']);console.log(c,a.coverage,a.result,a.display,a.reason||a.message,performance.now()-t);return a
}
mount([test]);assert.equal(code(sct,'138875005').result,true);
begin([test]);add(test,-1);assert.equal(code(sct,'138875005').result,true);
begin([us]);add(us);w.wasm_mount_abort();begin([us]);call('mount_commit',[],-1);assert.equal(code(sct,'138875005').result,true);
w.wasm_unmount();call('validate_code',['',sct,'138875005',''],-1);
mount([us,norm,core,ig],{roots:[5],routes:[[0,'StructureDefinition','http://hl7.org/fhir/StructureDefinition/Patient',null,4,2],[0,'CodeSystem',local,null,4,1],[0,'ValueSet',vs,null,5,1],[4,'CodeSystem',local,null,0,0]]});
assert.deepEqual(call('resolve',[JSON.stringify([0,'CodeSystem',local,null])]),[4,1]);
assert.equal(call('resolve',[JSON.stringify([4,'CodeSystem',local,null])]),null);
assert.equal(code(sct,'22298006').result,true);assert.equal(code(rx,'44').result,true);
assert.equal(code(local,'001',vs).result,true);
assert.equal(code(sct,'999999999999999999').coverage,'ProvenAbsent');
for(const [s,c] of [['http://unitsofmeasure.org','mg'],['urn:ietf:bcp:47','en-US'],['urn:ietf:bcp:13','text/plain']])assert.equal(code(s,c).result,true);
assert.equal(code(sct,'22298006',sct+'?fhir_vs=ecl/%3C%3C64572001').result,true);
assert.equal(code(sct,'22298006',sct+'?fhir_vs=ecl/%3C%3C71388002').result,false);
const oo=call('validate',[JSON.stringify({resourceType:'Patient',active:true}),'http://hl7.org/fhir/StructureDefinition/Patient']);
assert.equal(oo.resourceType,'OperationOutcome');assert(!oo.issue.some(i=>['error','fatal'].includes(i.severity)));console.log('patient',oo.issue?.map(i=>[i.severity,i.details?.text,i.diagnostics]));
console.log(call('stats'));assert(call('stats').memoryBytes<95*1024*1024);
w.wasm_unmount();
mount([core],{slots:[core.slot,{...us.slot,required:false}],policy:{language:'en-US',systemDefaults:[[...us.identity,us.h]]}});
for(const c of ['22298006','999999999999999999'])assert.equal(code(sct,c).coverage,'Uncovered');
assert.equal(call('coverage').complete,false);
fault=1;begin([test]);add(test,-1);fault=0;
assert.equal(code(local,'001').result,true);
w.wasm_unmount();mount([us]);assert.equal(code(sct,'22298006').result,true);
assert.equal(call('coverage').complete,true);w.wasm_unmount();
for(const fd of dbs.values())if(typeof fd==='number')fs.closeSync(fd);
console.log('PASS');
