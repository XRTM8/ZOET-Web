// Browser routing for the hosted Krmzi API and the direct Cinemana provider.
(function() {
  'use strict';

  const originalFetch = window.fetch;
  const backend = document.querySelector('meta[name="zoet-api-origin"]')?.content.replace(/\/+$/, '') || '';
  const hasBackend = /^https?:\/\/[^/\s]+/i.test(backend);

  // Recover visitors who last opened the unavailable source before this release.
  try {
    if (!hasBackend && !localStorage.getItem('zoet_web_source_v4') && (localStorage.getItem('zoet_source') || localStorage.getItem('otium_source')) === 'krmzi') {
      localStorage.setItem('zoet_source', 'cinemana');
      localStorage.setItem('otium_source', 'cinemana');
      localStorage.setItem('zoet_web_source_v4', '1');
    }
  } catch (_) {}

  const nativeSetAttr = Element.prototype.setAttribute;
  const trackSrcDesc = typeof HTMLTrackElement !== 'undefined'
    ? Object.getOwnPropertyDescriptor(HTMLTrackElement.prototype, 'src')
    : null;
  const mediaSrcDesc = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'src');
  const trackBlobMap = new WeakMap();
  const trackAbortMap = new WeakMap();

  const PRIVATE_HOST_RE = /^(?:localhost|127(?:\.\d+){3}|10(?:\.\d+){3}|192\.168(?:\.\d+){2}|172\.(?:1[6-9]|2\d|3[01])(?:\.\d+){2}|169\.254(?:\.\d+){2}|0\.0\.0\.0|\[::1\]|\[f[cd][0-9a-f:]+\])$/i;
  const ARABIC_RE = /[\u0600-\u06FF]/;
  const BIDI_START_RE = /^[\u202B\u2067\u200F]/;

  function validateSubtitleUrl(raw) {
    if (typeof raw !== 'string' || !raw.trim()) return null;
    try {
      const parsed = new URL(raw.trim());
      if (parsed.username || parsed.password) return null;
      if (PRIVATE_HOST_RE.test(parsed.hostname)) return null;
      if (parsed.protocol === 'https:') return parsed.href;
      if (parsed.protocol === 'http:' && /(?:^|\.)shabakaty\.com$/i.test(parsed.hostname)) {
        return parsed.href;
      }
      return null;
    } catch (_) {
      return null;
    }
  }

  function sanitizeCinemanaPath(raw) {
    if (typeof raw !== 'string') return null;
    const cleaned = raw.trim().replace(/^\/+/, '');
    if (!cleaned || cleaned.length > 512) return null;
    if (cleaned.includes('..') || cleaned.includes('\\') || cleaned.includes('//')) return null;
    if (/^[a-z][a-z0-9+.-]*:/i.test(cleaned) || /[\u0000-\u001F\u007F]/.test(cleaned)) return null;
    return cleaned;
  }

  function sanitizeCueLine(line) {
    const stripped = line.replace(/\{[^}]*\}/g, '').replace(/<[^>]*>/g, '').trim();
    if (!stripped) return '';
    if (ARABIC_RE.test(stripped) && !BIDI_START_RE.test(stripped)) {
      return '\u2067' + stripped + '\u2069';
    }
    return stripped;
  }

  function toWebVtt(rawText) {
    const text = (rawText || '').replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n').trim();
    if (!text) return '';
    const isVtt = /^WEBVTT(?:\s|$)/m.test(text.slice(0, 16));
    const lines = text.split('\n');
    const out = isVtt ? [] : ['WEBVTT', ''];
    for (let i = 0; i < lines.length; i++) {
      const raw = lines[i];
      const trimmed = raw.trim();
      if (!trimmed) {
        out.push('');
        continue;
      }
      if (isVtt && (i === 0 || /^NOTE(?:\s|$)/.test(trimmed) || /^STYLE(?:\s|$)/.test(trimmed))) {
        out.push(raw);
        continue;
      }
      if (/^\d+$/.test(trimmed) && !isVtt) {
        continue;
      }
      if (trimmed.includes('-->')) {
        out.push(
          trimmed.replace(
            /(\d{1,2}:\d{2}:\d{2}),(\d{3})\s*-->\s*(\d{1,2}:\d{2}:\d{2}),(\d{3})/,
            function(_, sTime, sMs, eTime, eMs) {
              const pad = (t) => t.split(':').length === 3 && t.indexOf(':') === 1 ? '0' + t : t;
              return pad(sTime) + '.' + sMs + ' --> ' + pad(eTime) + '.' + eMs;
            }
          )
        );
        continue;
      }
      const clean = sanitizeCueLine(trimmed);
      if (clean) out.push(clean);
    }
    return out.join('\n');
  }

  function hydrateSubtitleTrack(track, rawSrc) {
    if (!track || !rawSrc) return false;
    let parsed;
    try {
      parsed = new URL(rawSrc, window.location.href);
    } catch (_) {
      return false;
    }
    const isSameOrigin = parsed.origin === window.location.origin;
    if (!(isSameOrigin || rawSrc.startsWith('/api/')) || !parsed.pathname.includes('/api/cinemana/subtitle')) {
      return false;
    }
    const subUrl = validateSubtitleUrl(parsed.searchParams.get('url'));
    if (!subUrl) return true;

    const prevAbort = trackAbortMap.get(track);
    if (prevAbort) {
      try { prevAbort.abort(); } catch (_) {}
    }
    const abortCtrl = typeof AbortController !== 'undefined' ? new AbortController() : null;
    if (abortCtrl) trackAbortMap.set(track, abortCtrl);
    const timeoutId = abortCtrl ? setTimeout(() => abortCtrl.abort(), 10000) : null;

    const reqToken = String(Number(track.dataset.zoetSubSeq || '0') + 1);
    track.dataset.zoetSubSeq = reqToken;

    originalFetch.call(window, subUrl, abortCtrl ? { signal: abortCtrl.signal } : undefined)
      .then(function(resp) {
        if (!resp.ok) throw new Error('HTTP ' + resp.status);
        return resp.text();
      })
      .then(function(body) {
        if (track.dataset.zoetSubSeq !== reqToken) return;
        const vtt = toWebVtt(body);
        if (!vtt) return;
        const prev = trackBlobMap.get(track);
        if (prev) {
          try { URL.revokeObjectURL(prev); } catch (_) {}
        }
        const blobUrl = URL.createObjectURL(new Blob([vtt], { type: 'text/vtt; charset=utf-8' }));
        trackBlobMap.set(track, blobUrl);
        nativeSetAttr.call(track, 'src', blobUrl);
        if (track.track && track.hasAttribute('default')) {
          track.track.mode = 'showing';
        }
      })
      .catch(function(err) {
        if (err && err.name !== 'AbortError') {
          console.warn('[ZOET Subtitle Fetch]: failed');
        }
      })
      .finally(function() {
        if (timeoutId !== null) clearTimeout(timeoutId);
        if (abortCtrl && trackAbortMap.get(track) === abortCtrl) {
          trackAbortMap.delete(track);
        }
      });
    return true;
  }

  Element.prototype.setAttribute = function(name, value) {
    if (String(name).toLowerCase() === 'src' && typeof value === 'string') {
      if (this.tagName === 'TRACK' && hydrateSubtitleTrack(this, value)) return;
      if (hasBackend && this.tagName === 'VIDEO' && value.startsWith('/api/media?')) value = backend + value;
    }
    return nativeSetAttr.call(this, name, value);
  };

  if (hasBackend && mediaSrcDesc?.set) {
    Object.defineProperty(HTMLMediaElement.prototype, 'src', {
      ...mediaSrcDesc,
      set(value) {
        const target = typeof value === 'string' && value.startsWith('/api/media?') ? backend + value : value;
        mediaSrcDesc.set.call(this, target);
      }
    });
  }

  if (trackSrcDesc && trackSrcDesc.set) {
    Object.defineProperty(HTMLTrackElement.prototype, 'src', {
      configurable: true,
      enumerable: trackSrcDesc.enumerable,
      get: trackSrcDesc.get,
      set: function(value) {
        if (typeof value === 'string' && hydrateSubtitleTrack(this, value)) return;
        return trackSrcDesc.set.call(this, value);
      }
    });
  }

  if (typeof XMLHttpRequest !== 'undefined' && XMLHttpRequest.prototype.open) {
    const origXhrOpen = XMLHttpRequest.prototype.open;
    XMLHttpRequest.prototype.open = function(method, url) {
      let target = url;
      if (hasBackend && typeof url === 'string' && url.startsWith('/api/')) {
        target = backend + url;
      }
      const args = Array.prototype.slice.call(arguments);
      args[1] = target;
      return origXhrOpen.apply(this, args);
    };
  }

  function extractHeaders(src, dest) {
    if (!src) return;
    if (src instanceof Headers) {
      src.forEach((v, k) => { dest[k] = v; });
    } else if (Array.isArray(src)) {
      src.forEach(([k, v]) => { dest[k] = v; });
    } else {
      Object.assign(dest, src);
    }
  }

  window.fetch = function(resource, init) {
    let rawUrl = '';
    let reqMethod = 'GET';
    const reqHeaders = {};
    let reqSignal = null;

    if (typeof resource === 'string') {
      rawUrl = resource;
      if (init) {
        reqMethod = init.method || 'GET';
        reqSignal = init.signal || null;
        extractHeaders(init.headers, reqHeaders);
      }
    } else if (resource && typeof resource === 'object') {
      rawUrl = resource.url || '';
      reqMethod = (init && init.method) || resource.method || 'GET';
      reqSignal = (init && init.signal) || resource.signal || null;
      if (init && init.headers) {
        extractHeaders(init.headers, reqHeaders);
      } else if (resource.headers) {
        try { extractHeaders(resource.headers, reqHeaders); } catch (_) {}
      }
    }

    let parsed;
    try {
      parsed = new URL(rawUrl, window.location.href);
    } catch (_) {
      return originalFetch.call(this, resource, init);
    }

    const isSameOrigin = parsed.origin === window.location.origin;
    const hasApiPath = parsed.pathname.includes('/api/');
    if (!hasApiPath || (!isSameOrigin && !rawUrl.startsWith('/api/'))) {
      return originalFetch.call(this, resource, init);
    }

    const apiIdx = parsed.pathname.indexOf('/api/');
    const apiSubpath = parsed.pathname.substring(apiIdx + 5);

    if (hasBackend && !apiSubpath.startsWith('cinemana')) {
      const targetUrl = backend + '/api/' + apiSubpath + parsed.search;
      const forwardOptions = { method: reqMethod, headers: reqHeaders, signal: reqSignal };
      if (init && init.body) forwardOptions.body = init.body;
      return originalFetch.call(this, targetUrl, forwardOptions);
    }

    if (apiSubpath.startsWith('cinemana')) {
      if (apiSubpath.startsWith('cinemana/subtitle')) {
        const subUrl = validateSubtitleUrl(parsed.searchParams.get('url'));
        if (!subUrl) {
          return Promise.resolve(new Response(JSON.stringify({ error: 'رابط الترجمة غير صالح', isSuccess: false }), {
            status: 400,
            headers: { 'Content-Type': 'application/json; charset=utf-8' }
          }));
        }
        return originalFetch.call(this, subUrl, { method: 'GET', signal: reqSignal });
      }

      const cleanPath = sanitizeCinemanaPath(parsed.searchParams.get('path'));
      if (cleanPath) {
        const targetUrl = 'https://cinemana.shabakaty.com/api/android/' + cleanPath;
        const headers = Object.assign({}, reqHeaders, { 'Accept': 'application/json' });
        return originalFetch.call(this, targetUrl, {
          method: 'GET',
          headers: headers,
          signal: reqSignal
        }).catch(function(err) {
          if (!err || err.name !== 'AbortError') {
            console.warn('[ZOET Cinemana Fetch]: request failed');
          }
          throw err;
        });
      }
      return Promise.resolve(new Response(JSON.stringify({ error: 'طلب سينمانا غير صالح', isSuccess: false }), {
        status: 400,
        headers: { 'Content-Type': 'application/json; charset=utf-8' }
      }));
    }

    if (/^(home|series|episodes|episode|search)(\/|$)/.test(apiSubpath)) {
      return Promise.resolve(new Response(JSON.stringify({ error: 'المصدر غير متاح حالياً', isSuccess: false }), {
        status: 503,
        headers: { 'Content-Type': 'application/json; charset=utf-8' }
      }));
    }

    return originalFetch.call(this, resource, init);
  };

  function initWebGateway() {
    const nativePlayer = document.getElementById('nativePlayer');
    if (nativePlayer && 'MutationObserver' in window) {
      new MutationObserver((mutations) => {
        mutations.forEach((m) => {
          m.removedNodes.forEach((node) => {
            if (node && node.tagName === 'TRACK') {
              const abortCtrl = trackAbortMap.get(node);
              if (abortCtrl) {
                try { abortCtrl.abort(); } catch (_) {}
                trackAbortMap.delete(node);
              }
              const prev = trackBlobMap.get(node);
              if (prev) {
                try { URL.revokeObjectURL(prev); } catch (_) {}
                trackBlobMap.delete(node);
              }
            }
          });
        });
      }).observe(nativePlayer, { childList: true });
    }
  }

  if ('serviceWorker' in navigator) {
    const hadController = !!navigator.serviceWorker.controller;
    let refreshing = false;
    let pendingReload = false;

    const isWatching = () => {
      const player = document.getElementById('mobilePlayer');
      const v = document.getElementById('nativePlayer');
      const playerVisible = !!(player && !player.classList.contains('hidden'));
      return playerVisible && !!(v && !v.ended && v.readyState > 1);
    };

    const recentlyReloaded = () => {
      try {
        const last = Number(sessionStorage.getItem('zoet_sw_reloaded_at') || '0');
        return Date.now() - last < 30000;
      } catch (_) {
        return false;
      }
    };

    const safeReload = () => {
      if (!hadController || refreshing || recentlyReloaded()) return;
      if (isWatching()) {
        pendingReload = true;
        return;
      }
      refreshing = true;
      try { sessionStorage.setItem('zoet_sw_reloaded_at', String(Date.now())); } catch (_) {}
      window.location.reload();
    };

    document.addEventListener('visibilitychange', () => {
      if (pendingReload && document.visibilityState === 'hidden' && !isWatching()) {
        safeReload();
      }
    });
    document.addEventListener('ended', () => {
      if (pendingReload && !isWatching()) safeReload();
    }, true);

    navigator.serviceWorker.addEventListener('controllerchange', safeReload);
    navigator.serviceWorker.getRegistration().then((reg) => {
      if (!reg) return;
      reg.addEventListener('updatefound', () => {
        const nextWorker = reg.installing;
        if (!nextWorker) return;
        nextWorker.addEventListener('statechange', () => {
          if (nextWorker.state === 'installed' && navigator.serviceWorker.controller) {
            nextWorker.postMessage({ type: 'SKIP_WAITING' });
          }
        });
      });
    }).catch(() => {});
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', initWebGateway);
  } else {
    initWebGateway();
  }
})();
