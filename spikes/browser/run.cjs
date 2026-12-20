// Starts the listener, a local page server and a headless Edge with a new profile; prints the result.
const http=require('http'),fs=require('fs'),path=require('path'),os=require('os'),{spawn}=require('child_process');
const [listener,edge]=process.argv.slice(2), web=path.join(__dirname,'web');
const types={'.html':'text/html','.js':'text/javascript','.wasm':'application/wasm'};
const profile=fs.mkdtempSync(path.join(os.tmpdir(),'mush-edge-'));
let browser; const l=spawn(listener,['listen','n0'],{stdio:['ignore','pipe','ignore']});
const end=(text,code)=>{console.log(text);l.kill();browser?.kill();srv.close();srv.closeAllConnections();setTimeout(()=>{try{fs.rmSync(profile,{recursive:true,force:true,maxRetries:5})}catch{};process.exit(code)},1500)};
const srv=http.createServer((q,s)=>{
  if(q.method==='POST'){let b='';q.on('data',d=>b+=d).on('end',()=>{s.end();end(b,b.startsWith('OK')?0:1)});return}
  const f=path.join(web,q.url==='/'?'index.html':path.normalize(q.url.split('?')[0]));
  if(!f.startsWith(web)||!fs.existsSync(f)){s.writeHead(404).end();return}
  s.writeHead(200,{'content-type':types[path.extname(f)]||'application/octet-stream'}).end(fs.readFileSync(f));
}).listen(0,'127.0.0.1',()=>{let b='';l.stdout.on('data',d=>{b+=d;const m=b.match(/ID ([0-9a-f]{64})/);
  if(m&&!browser)browser=spawn(edge,['--headless=new','--no-first-run','--user-data-dir='+profile,`http://127.0.0.1:${srv.address().port}/#${m[1]}`],{stdio:'ignore'})})});
setTimeout(()=>end('ERROR no result in 60 s',1),60000).unref();
