/* Browser platform cache. Catalogue and playback logic run in Rust/WASM. */
'use strict';
const CACHE='zoet-shell-4.0.2-web2';
const SHELL=['./','./index.html','./styles.css?v=4.0.2','./web-gateway.js?v=4.0.2','./manifest.json','./wasm/otium_ui.js?v=4.0.2','./wasm/otium_ui_bg.wasm?v=4.0.2','./vendor/hls/hls.min.js','./fonts/tajawal.css','./icons/icon-192.png','./icons/icon-512.png',...Array.from({length:10},(_,i)=>`./fonts/tajawal-${i+1}.woff2`)];
self.addEventListener('install',event=>event.waitUntil(caches.open(CACHE).then(cache=>cache.addAll(SHELL)).then(()=>self.skipWaiting())));
self.addEventListener('activate',event=>event.waitUntil((async()=>{
  const names=await caches.keys();
  await Promise.all(names.filter(name=>(name.startsWith('krmzi-')||name.startsWith('otium-shell-')||name.startsWith('zoet-shell-'))&&name!==CACHE).map(name=>caches.delete(name)));
  await self.clients.claim();
})()));
self.addEventListener('message',event=>{
  if(event.data&&event.data.type==='SKIP_WAITING'){
    self.skipWaiting();
  }
});
self.addEventListener('fetch',event=>{
  const request=event.request,url=new URL(request.url);
  if(request.method!=='GET'||url.origin!==self.location.origin||url.pathname.startsWith('/api/'))return;
  if(request.mode==='navigate'){
    event.respondWith(
      fetch(request).then(response=>{
        if(response&&response.ok){
          const copy=response.clone();
          caches.open(CACHE).then(cache=>cache.put('./index.html',copy)).catch(()=>{});
        }
        return response;
      }).catch(()=>caches.open(CACHE).then(cache=>cache.match('./index.html')))
    );
    return;
  }
  if(/\.(css|js|wasm)$/.test(url.pathname)){
    event.respondWith(caches.open(CACHE).then(async cache=>{
      try{
        const response=await fetch(request);
        if(response&&response.ok)await cache.put(request,response.clone());
        return response;
      }catch{
        return (await cache.match(request))||(await cache.match(request,{ignoreSearch:true}))||(await cache.match(url.pathname))||Response.error();
      }
    }));
    return;
  }
  if(/\.(woff2|png|svg|json)$/.test(url.pathname)){
    event.respondWith(caches.open(CACHE).then(async cache=>{
      const saved=await cache.match(request);if(saved)return saved;
      try{const response=await fetch(request);if(response&&response.ok)await cache.put(request,response.clone());return response;}catch{return Response.error();}
    }));
  }
});
