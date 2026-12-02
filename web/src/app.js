import {presentationTiming,frameIndexAt} from './timing.js';
const $=id=>document.getElementById(id), video=$('video');
let work = { phase: 'idle' };
let preview = null;
let urls = [], selectedFiles = [];
const url=(bytes,type)=>{const u=URL.createObjectURL(new Blob([bytes],{type}));urls.push(u);return u;};
function status(text,error=false){$('work-status').textContent=text;$('work-status').classList.toggle('error',error);}

function setWork(next) {
 const previous = work;
 work = next;
 switch (previous.phase) {
  case 'fetching': previous.controller.abort(); break;
  case 'reading': previous.reader?.abort(); break;
  case 'parsing': previous.worker.terminate(); break;
 }
 const busy = next.phase !== 'idle';
 $('cancel').hidden = !busy;
 $('progress').hidden = !busy;
 $('demo').disabled = busy;
 $('apple-demo').disabled = busy;
 $('reparse').disabled = busy || !selectedFiles.length;
}

function abortSeek(){preview?.abortSeek?.();}
function cancel(){
 setWork({phase:'idle'});
 clearMedia();
 status('已取消；没有写入或上传文件。');
}
function clearMedia(){abortSeek();video.onloadedmetadata=null;video.onerror=null;$('still').onload=null;$('still').onerror=null;video.pause();video.removeAttribute('src');video.load();$('still').removeAttribute('src');for(const u of urls)URL.revokeObjectURL(u);urls=[];preview=null;for(const id of ['show-still','show-video','play','mute','seek','cover-time','previous-frame','next-frame','frame-fallback','download-manifest'])$(id).disabled=true;$('resources').replaceChildren();$('resource-count').textContent='0 项';for(const id of ['format','photo-time','frame-times','association','color','duration','current'])$(id).textContent='—';$('diagnostics').replaceChildren();$('preview-message').textContent='';for(const key of ['photoTimeExact','frameCount','frameIndex','currentTime'])delete $('stage').dataset[key];show('still');}
function read(file,total,completed,reading){return new Promise((resolve,reject)=>{
 const reader = new FileReader();
 reading.reader = reader;
 reader.onprogress=e=>{if(work===reading&&e.lengthComputable){$('progress').max=total;$('progress').value=completed+e.loaded;status(`本地读取 ${((completed+e.loaded)/total*100).toFixed(0)}%`);}};
 reader.onload=()=>resolve(reader.result);
 reader.onerror=()=>reject(reader.error??new Error('文件读取失败'));
 reader.onabort=()=>reject(new DOMException('读取已取消','AbortError'));
 reader.readAsArrayBuffer(file);
});}
function explain(error){const m={identifierMismatch:'照片与视频的 Apple 配对标识不同。请使用属于同一 Live Photo 的资源。',missingPairMetadata:'未找到完整的 Apple 配对元数据。若是普通照片与视频，请明确勾选独立素材关联后重试。',inputLimit:'输入或帧数超过本页预算。请使用合计不超过 128 MiB 的资源。',invalidInput:'核心未能验证这些输入。支持的动态照片容器，或合法的照片与 MP4/MOV 素材才可读取。'};return (m[error.code]??'解析失败')+` (${error.code}): ${error.message}`;}
async function openFiles(files){
 const list=Array.from(files);selectedFiles=list;cancel();
 if(list.length<1||list.length>2){status('请选择一个动态照片文件，或两份照片与视频资源。',true);return;}
 const total=list.reduce((n,f)=>n+f.size,0);if(total>128*1024*1024||total===0){status('文件为空或合计超过 128 MiB。',true);return;}
 if(list.length===2){const movies=list.filter(f=>f.type.startsWith('video/')||/\.(mp4|mov)$/i.test(f.name));if(movies.length!==1){status('两份文件中需要一张照片和一段 MP4 / MOV 视频。',true);return;}list.sort((a,b)=>Number(a===movies[0])-Number(b===movies[0]));}
 const declared=$('declared').checked, timeValue=$('time-value').value.trim(),timescale=Number($('time-scale').value);
 if(declared&&timeValue&&(!/^-?\d+$/.test(timeValue)||!Number.isInteger(timescale)||timescale<1||timescale>0xffffffff)){status('照片时刻需要整数分子和有效的 timescale。',true);return;}
 const reading = {phase:'reading', reader:null};
 setWork(reading);
 status('正在本地读取…');$('progress').value=0;$('progress').max=total;
 let current = reading;
 try {
  let completed=0;
  const buffers=[];
  for(const file of list){
   buffers.push(await read(file,total,completed,reading));
   if(work!==reading)return;
   completed+=file.size;
  }
  $('progress').removeAttribute('value');status('Rust 核心解析与校验中…');
  const worker=new Worker('./worker.js',{type:'module'});
  const parsing={phase:'parsing',worker};
  current=parsing;
  setWork(parsing);
  worker.onerror=()=>{
   if(work!==parsing)return;
   setWork({phase:'idle'});
   status('本地 WASM 加载失败。请先构建展示页并通过本地服务打开。',true);
  };
  worker.onmessage=({data})=>{
   if(work!==parsing||data.phase==='parse')return;
   setWork({phase:'idle'});
   if(data.error){status(explain(data.error),true);return;}
   render(data,list.map(f=>f.name));
   status('解析完成 · 原始资源未改写 · 文件留在本机');
  };
  worker.postMessage({buffers,declared,timeValue,timescale},buffers);
 } catch(error) {
  if(work===current){setWork({phase:'idle'});status(String(error),true);}
 }
}

function show(which) {
 const cover=preview?.cover;
 if(preview)preview.display=which;
 $('still').hidden=which!=='still'||cover?.phase!=='ready';
 $('frame-cover').hidden=which!=='still'||cover?.phase!=='frame';
 video.hidden=which!=='video'||preview?.video!=='ready';
 $('empty').hidden=Boolean(preview);
 $('stage-label').hidden=!preview;
 $('stage-label').textContent=which==='video'?'原始视频 · 浏览器解码':cover?.phase==='frame'?'兼容封面 · 视频帧，非原图':cover?.source==='provided'?'兼容封面 · 用户提供，非原图':'原始封面';
 $('show-still').setAttribute('aria-pressed',String(which==='still'));
 $('show-video').setAttribute('aria-pressed',String(which==='video'));
 if(which==='still')video.pause();
}
function updateTime(){const t=video.currentTime;$('current').textContent=`${t.toFixed(3)} s`;$('seek').value=String(t);$('stage').dataset.currentTime=String(t);$('stage').dataset.frameIndex=String(preview?frameIndexAt(preview.timing.frameTimes,t):-1);}
async function seekTo(time,session=preview){if(session!==preview)throw new DOMException('输入已替换','AbortError');if(session?.video!=='ready')throw new Error('视频尚未准备好');abortSeek();if(!Number.isFinite(time)||time<0||time>=video.duration)throw new Error('照片时刻不在可播放视频区间');video.pause();if(Math.abs(video.currentTime-time)<1e-8){updateTime();return;}await new Promise((resolve,reject)=>{const timer=setTimeout(()=>{cleanup();reject(new Error('浏览器寻帧超时'));},5000);function cleanup(){clearTimeout(timer);video.removeEventListener('seeked',done);video.removeEventListener('error',failed);if(session.abortSeek===aborted)session.abortSeek=null;}function aborted(){cleanup();reject(new DOMException('寻帧已取消','AbortError'));}function done(){if(video.seeking||Math.abs(video.currentTime-time)>1e-7)return;cleanup();if(session!==preview){reject(new DOMException('输入已替换','AbortError'));return;}updateTime();resolve();}function failed(){if(!video.error)return;cleanup();reject(new Error('浏览器无法解码此帧'));}session.abortSeek=aborted;video.addEventListener('seeked',done);video.addEventListener('error',failed);video.currentTime=time;});}
function previewMessage(message){$('preview-message').textContent=message;}
function previewError(error,session=preview){if(session===preview&&error.name!=='AbortError')previewMessage(String(error));}
function coverImage(src,source,session) {
 const still=$('still');
 const loading={phase:'loading',source,url:src};
 session.cover=loading;
 still.onload=()=>{
  if(session!==preview||session.cover!==loading||still.currentSrc!==src||!still.complete||!still.naturalWidth)return;
  session.cover={...loading,phase:'ready'};
  show(session.display);
 };
 still.onerror=()=>{
  if(session!==preview||session.cover!==loading||still.src!==src||!still.complete||still.naturalWidth)return;
  session.cover={...loading,phase:'failed'};
  show(session.display);
  previewMessage('浏览器无法解码原始照片（HEIC 等支持因系统而异）。可从视频生成兼容封面，或另选 JPEG/PNG；原图未修改。');
 };
 still.src=src;
}
function render(data,names){clearMedia();const m=data.manifest;const timing=presentationTiming(m);
 const session={manifest:m,timing,video:'loading',display:'still',cover:null,abortSeek:null};
 preview=session;
 $('format').textContent=m.format;$('photo-time').textContent=m.photoTime?`${m.photoTime.value} / ${m.photoTime.timescale} s`:'未知（未补造）';$('frame-times').textContent=timing.frameTimes.length?`${timing.frameTimes.length} 帧 · 来自 sample tables`:`不可用${timing.reason?' · '+timing.reason:''}`;$('association').textContent=m.pairIdentifier?`Apple 标识：${m.pairIdentifier}`:m.format==='Unspecified'?'用户声明的素材关联':`${m.dialect} · ${m.timeSource??'照片时刻未知'}`;
 const facts=m.stillMetadata;$('color').textContent=facts.status==='observed'?`EXIF ${facts.exifOrientation??'未知'} · ${facts.color.length?facts.color.map(c=>c.hdrTransfer??c.kind).join(', '):'色彩/HDR 未声明'}`:facts.reason;
 const diagnostics=$('diagnostics');diagnostics.replaceChildren();for(const d of m.diagnostics.length?m.diagnostics:['结构与资源校验通过；浏览器解码能力另行检测。']){const li=document.createElement('li');li.textContent=d;diagnostics.append(li);}
 const stillUrl=url(data.still,m.stillMime),movieUrl=url(data.movie,m.movieMime);coverImage(stillUrl,'original',session);video.muted=true;$('mute').textContent='静音';$('mute').setAttribute('aria-pressed','true');$('show-still').disabled=false;$('download-manifest').disabled=false;
 video.onloadedmetadata=async()=>{if(session!==preview||video.currentSrc!==movieUrl||!Number.isFinite(video.duration)||video.duration<=0)return;session.video='ready';for(const control of ['show-video','play','mute','seek'])$(control).disabled=false;$('seek').max=String(video.duration);$('duration').textContent=`${video.duration.toFixed(3)} s`;
 const time=timing.photoTime;if(time!==null&&time>=0&&time<video.duration){$('cover-time').disabled=false;$('frame-fallback').disabled=false;try{await seekTo(time,session);}catch(e){previewError(e,session);}}
 if(session!==preview||session.video!=='ready')return;
 if(timing.frameTimes.length){$('previous-frame').disabled=false;$('next-frame').disabled=false;}
 show(session.display);};
 video.onerror=()=>{if(session!==preview||video.currentSrc!==movieUrl||!video.error)return;session.video='failed';abortSeek();for(const control of ['show-video','play','mute','seek','cover-time','previous-frame','next-frame','frame-fallback'])$(control).disabled=true;previewMessage('浏览器无法播放原始视频（如 HEVC/MOV）。仍可查看元数据、提取原始资源与选择 JPEG/PNG 预览封面；本页没有隐式转码。');show('still');};video.src=movieUrl;
 const rows=$('resources');rows.replaceChildren();for(const r of m.resources){const tr=document.createElement('tr');for(const value of [r.role,r.mime,r.extents.map(e=>`${names[r.sourceIndex]??r.sourceIndex}: [${e.start}, ${e.end})`).join(' + ')]){const td=document.createElement('td');td.textContent=value;tr.append(td);}const td=document.createElement('td');if(['PrimaryStill','PrimaryMotionVideo'].includes(r.role)){const a=document.createElement('a');a.href=r.role==='PrimaryStill'?stillUrl:movieUrl;a.download=r.role==='PrimaryStill'?`original.${m.stillMime==='image/jpeg'?'jpg':m.stillMime==='image/avif'?'avif':'heic'}`:`original.${m.movieMime==='video/quicktime'?'mov':'mp4'}`;a.textContent='原始字节 ↓';td.append(a);}else td.textContent='清单中保留';tr.append(td);rows.append(tr);}$('resource-count').textContent=`${m.resources.length} 项`;previewMessage('原图与视频字节由核心精确提取。播放器时间为浏览器近似值；右侧保留精确时刻。');show('still');
 $('stage').dataset.photoTimeExact=m.photoTime?`${m.photoTime.value}/${m.photoTime.timescale}`:'unknown';$('stage').dataset.frameCount=String(timing.frameTimes.length);
}
$('files').onchange=e=>openFiles(e.target.files);$('reparse').onclick=()=>openFiles(selectedFiles);$('declared').onchange=()=>$('declared-time').hidden=!$('declared').checked;
$('drop').ondragover=e=>{e.preventDefault();$('drop').classList.add('drag');};$('drop').ondragleave=()=>$('drop').classList.remove('drag');$('drop').ondrop=e=>{e.preventDefault();$('drop').classList.remove('drag');openFiles(e.dataTransfer.files);};
async function demo(apple) {
 cancel();
 const fetching={phase:'fetching',controller:new AbortController()};
 setWork(fetching);
 try {
  const names=apple?['apple-still.jpg','apple-paired.mov']:['motion-photo.jpg'];
  const files=await Promise.all(names.map(async name=>{
   const response=await fetch(`./demo/${name}`,{signal:fetching.controller.signal});
   if(!response.ok)throw new Error('示例文件未构建');
   return new File([await response.blob()],name);
  }));
  if(work!==fetching)return;
  $('declared').checked=false;
  $('declared-time').hidden=true;
  await openFiles(files);
 } catch(error) {
  if(work===fetching){setWork({phase:'idle'});status(String(error),true);}
 }
}
$('demo').onclick=()=>demo(false);$('apple-demo').onclick=()=>demo(true);$('cancel').onclick=cancel;$('show-still').onclick=()=>show('still');$('show-video').onclick=()=>show('video');
async function play(){if(preview?.video!=='ready')return;const session=preview;show('video');try{if(video.paused){if(video.currentTime>=video.duration-.02)await seekTo(0,session);if(session!==preview)return;await video.play();}else video.pause();}catch(e){previewError(e,session);}}
$('play').onclick=play;video.onplay=()=>$('play').textContent='Ⅱ 暂停';video.onpause=()=>$('play').textContent='▶ 播放';video.ontimeupdate=updateTime;
$('mute').onclick=()=>{video.muted=!video.muted;$('mute').textContent=video.muted?'静音':'有声';$('mute').setAttribute('aria-pressed',String(video.muted));};
$('stage').onkeydown=e=>{if(e.code==='Space'){e.preventDefault();play();}else if(e.key.toLowerCase()==='m'&&!$('mute').disabled)$('mute').click();};
$('seek').oninput=async()=>{const session=preview;try{show('video');await seekTo(Math.min(Number($('seek').value),video.duration-.001),session);}catch(e){previewError(e,session);}};
$('cover-time').onclick=async()=>{const session=preview;try{show('video');const exact=session.timing.exactPhotoTime;await seekTo(session.timing.photoTime,session);if(session===preview)previewMessage(`已定位照片时刻：${exact.value}/${exact.timescale} s；浏览器定位 ${video.currentTime.toFixed(6)} s。`);}catch(e){previewError(e,session);}};
function step(direction){const session=preview,{timing}=session,current=frameIndexAt(timing.frameTimes,video.currentTime+1e-8);const index=Math.max(0,Math.min(timing.frameTimes.length-1,current+direction));show('video');seekTo(timing.frameTimes[index],session).catch(e=>previewError(e,session));}
$('previous-frame').onclick=()=>step(-1);$('next-frame').onclick=()=>step(1);
$('frame-fallback').onclick=async()=>{const session=preview,{timing}=session;try{await seekTo(timing.photoTime,session);if(session!==preview)return;const canvas=$('frame-cover');canvas.width=video.videoWidth;canvas.height=video.videoHeight;canvas.getContext('2d').drawImage(video,0,0);canvas.dataset.sourceTime=`${timing.exactPhotoTime.value}/${timing.exactPhotoTime.timescale}`;setCoverFrame(session);show('still');previewMessage('兼容封面来自照片时刻的视频帧，受浏览器寻帧和色彩显示影响。它不是原始照片或 HDR 渲染结果。');}catch(e){previewError(e,session);}};
function releaseProvidedCover(session) {
 const cover=session.cover;
 if(cover?.source!=='provided')return;
 URL.revokeObjectURL(cover.url);
 urls=urls.filter(value=>value!==cover.url);
}
function setCoverFrame(session) {
 releaseProvidedCover(session);
 session.cover={phase:'frame'};
}
$('compatible-cover').onchange=e=>{
 const file=e.target.files[0],session=preview;
 if(!file||!session)return;
 if(!['image/jpeg','image/png'].includes(file.type)||file.size>20*1024*1024){previewMessage('请选择不超过 20 MiB 的 JPEG/PNG 兼容封面。');return;}
 releaseProvidedCover(session);
 coverImage(url(file,file.type),'provided',session);
 show('still');
 previewMessage('当前封面由你提供；没有验证为原始资源的像素等价版本。原始下载保持不变。');
};
$('download-manifest').onclick=()=>{const a=document.createElement('a');a.href=url(JSON.stringify(preview.manifest,null,2),'application/json');a.download='liblivephoto-inspection.json';a.click();};
window.addEventListener('pagehide',cancel);
