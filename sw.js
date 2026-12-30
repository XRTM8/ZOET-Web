/* Browser platform cache. Catalogue and playback logic run in Rust/WASM. */
'use strict';
const CACHE='zoet-shell-4.4.1';
const CORE_SHELL=[
  './',
  './index.html',
  './styles.css?v=4.4.1',
  './web-gateway.js?v=4.4.1',
  './manifest.json',
  './wasm/otium_ui.js?v=4.4.1',
  './wasm/otium_ui_bg.wasm?v=4.4.1',
  './vendor/hls/hls.min.js',
  './fonts/tajawal.css',
  './icons/icon-192.png',
  './icons/icon-512.png'
];
const OPTIONAL_SHELL=Array.from({length:10},(_,i)=>`./fonts/tajawal-${i+1}.woff2`);

const OFFLINE_HTML='<!doctype html><html lang="ar" dir="rtl"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover"><meta name="theme-color" content="#000000"><title>ZOET</title><style>body{margin:0;min-height:100dvh;display:grid;place-items:center;background:#000;color:#f5f5f5;font-family:Tajawal,system-ui,sans-serif;text-align:center;padding:24px}main{max-width:340px;border:1px solid #222;border-radius:16px;background:#0a0a0a;padding:28px 24px}h1{font-size:20px;margin:0 0 8px}p{font-size:14px;color:#9a9aa0;margin:0 0 20px;line-height:1.7}button{min-height:44px;padding:0 24px;border:0;border-radius:999px;background:#fff;color:#000;font:inherit;font-weight:700;cursor:pointer}</style></head><body><main><h1>لا يوجد اتصال</h1><p>تعذّر تحميل التطبيق دون اتصال بالإنترنت. تحقّق من الشبكة وأعد المحاولة.</p><button onclick="location.reload()">إعادة المحاولة</button></main></body></html>';

function isCacheable(response){
  return !!(response&&response.ok&&response.status===200&&response.type==='basic');
}

self.addEventListener('install',event=>{
  event.waitUntil((async()=>{
    const cache=await caches.open(CACHE);
    await cache.addAll(CORE_SHELL);
    await Promise.allSettled(OPTIONAL_SHELL.map(url=>cache.add(url)));
  })());
});

self.addEventListener('activate',event=>{
  event.waitUntil((async()=>{
    const names=await caches.keys();
    await Promise.all(
      names
        .filter(name=>(name.startsWith('krmzi-')||name.startsWith('otium-shell-')||name.startsWith('zoet-shell-'))&&name!==CACHE)
        .map(name=>caches.delete(name))
    );
    await self.clients.claim();
  })());
});

self.addEventListener('message',event=>{
  if(event.data&&event.data.type==='SKIP_WAITING'){
    self.skipWaiting();
  }
});

self.addEventListener('fetch',event=>{
  const request=event.request;
  if(request.method!=='GET')return;
  let url;
  try{
    url=new URL(request.url);
  }catch{
    return;
  }
  if(url.origin!==self.location.origin||url.pathname.includes('/api/'))return;

  if(request.mode==='navigate'){
    event.respondWith((async()=>{
      const cache=await caches.open(CACHE);
      try{
        const response=await fetch(request);
        if(isCacheable(response)){
          event.waitUntil(cache.put('./index.html',response.clone()).catch(()=>{}));
        }
        return response;
      }catch{
        return (await cache.match('./index.html'))
          ||(await cache.match('./'))
          ||new Response(OFFLINE_HTML,{status:503,headers:{'Content-Type':'text/html; charset=utf-8','Cache-Control':'no-store'}});
      }
    })());
    return;
  }

  if(/\.(css|js|wasm)$/.test(url.pathname)){
    event.respondWith((async()=>{
      const cache=await caches.open(CACHE);
      try{
        const response=await fetch(request);
        if(isCacheable(response)){
          event.waitUntil(cache.put(request,response.clone()).catch(()=>{}));
        }
        return response;
      }catch{
        return (await cache.match(request))
          ||(await cache.match(request,{ignoreSearch:true}))
          ||Response.error();
      }
    })());
    return;
  }

  if(/\.json$/.test(url.pathname)){
    event.respondWith((async()=>{
      const cache=await caches.open(CACHE);
      const saved=await cache.match(request);
      const fresh=fetch(request).then(response=>{
        if(isCacheable(response)){
          event.waitUntil(cache.put(request,response.clone()).catch(()=>{}));
        }
        return response;
      }).catch(()=>null);
      if(saved){
        event.waitUntil(fresh);
        return saved;
      }
      return (await fresh)||Response.error();
    })());
    return;
  }

  if(/\.(woff2|png|svg)$/.test(url.pathname)){
    event.respondWith((async()=>{
      const cache=await caches.open(CACHE);
      const saved=await cache.match(request);
      if(saved)return saved;
      try{
        const response=await fetch(request);
        if(isCacheable(response)){
          event.waitUntil(cache.put(request,response.clone()).catch(()=>{}));
        }
        return response;
      }catch{
        return Response.error();
      }
    })());
  }
});
