// Pre-paint theme initialization to prevent blank white flash before React & CSS mount
(function applyInitialTheme() {
  try {
    var raw = localStorage.getItem('teledrive-ui-storage');
    var theme = 'system';
    if (raw) {
      var parsed = JSON.parse(raw);
      if (parsed && parsed.state && typeof parsed.state.theme === 'string') {
        theme = parsed.state.theme;
      }
    }
    var prefersDark =
      typeof window.matchMedia === 'function' &&
      window.matchMedia('(prefers-color-scheme: dark)').matches;
    if (theme === 'dark' || (theme === 'system' && prefersDark)) {
      document.documentElement.classList.add('dark');
    } else if (theme === 'light') {
      document.documentElement.classList.add('light');
    }
  } catch (e) {
    // Ignore restricted localStorage or malformed storage JSON
  }
})();

function isRootMounted() {
  if (window.__TELEDRIVE_MOUNTED__) return true;
  var root = document.getElementById('root');
  return Boolean(root && root.children && root.children.length > 0);
}

function getRecoveryPalette() {
  var html = document.documentElement;
  var prefersDark =
    typeof window.matchMedia === 'function' &&
    window.matchMedia('(prefers-color-scheme: dark)').matches;
  var isDark = html.classList.contains('dark') || (!html.classList.contains('light') && prefersDark);
  if (isDark) {
    return {
      bg: '#000000',
      card: '#111214',
      cardBorder: 'rgba(255,255,255,0.1)',
      cardShadow: '0 18px 48px -8px rgba(0,0,0,0.75)',
      ringDashed: 'rgba(168,199,250,0.22)',
      ringBg: 'rgba(168,199,250,0.08)',
      ringBorder: 'rgba(168,199,250,0.2)',
      tileBg: '#141518',
      primary: '#a8c7fa',
      primaryInk: '#003258',
      text: '#e3e3e3',
      muted: '#8e918f',
      secondaryBorder: 'rgba(255,255,255,0.14)',
      codeBg: '#0a0a0a',
    };
  }
  return {
    bg: '#f8fafd',
    card: '#ffffff',
    cardBorder: '#e0e3e7',
    cardShadow: '0 12px 36px -8px rgba(15,23,42,0.1)',
    ringDashed: 'rgba(11,87,208,0.24)',
    ringBg: 'rgba(11,87,208,0.055)',
    ringBorder: 'rgba(11,87,208,0.16)',
    tileBg: '#ffffff',
    primary: '#0b57d0',
    primaryInk: '#ffffff',
    text: '#1f1f1f',
    muted: '#444746',
    secondaryBorder: '#d3d7dc',
    codeBg: '#f0f4f9',
  };
}

function showFatalBootScreen(reason) {
  if (isRootMounted()) return;
  if (reason) {
    console.error('[TeleDrive Boot Recovery]', reason);
  }

  var existingFallback = document.getElementById('teledrive-fatal-error');
  if (existingFallback) return;

  var mountPoint = document.body || document.documentElement;
  if (!mountPoint) {
    window.addEventListener('DOMContentLoaded', function () {
      showFatalBootScreen(reason);
    }, { once: true });
    return;
  }

  var p = getRecoveryPalette();
  var detailText = reason
    ? (typeof reason === 'string'
        ? reason
        : (reason.name ? reason.name + ': ' : '') + (reason.message || String(reason)))
    : '';

  var fallback = document.createElement('div');
  fallback.id = 'teledrive-fatal-error';
  fallback.style.cssText =
    'position:fixed;inset:0;width:100vw;height:100vh;background:' + p.bg +
    ';display:flex;flex-direction:column;align-items:center;justify-content:center;' +
    'color:' + p.text + ';font-family:Inter,-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;' +
    'padding:24px;text-align:center;box-sizing:border-box;z-index:999999;user-select:none;';

  // Phosphor-style duotone CloudWarning glyph matched to ErrorBoundary.tsx
  var cloudWarningSvg =
    '<svg width="34" height="34" viewBox="0 0 256 256" fill="none" aria-hidden="true">' +
      '<path d="M160 40A88.09 88.09 0 0 0 81.29 88.67 64 64 0 1 0 72 208h88a80 80 0 0 0 0-160Z" fill="' + p.primary + '" fill-opacity="0.18"/>' +
      '<path d="M160 40a88.09 88.09 0 0 0-78.71 48.67 64 64 0 1 0-9.29 127.33h88a80 80 0 0 0 0-160Zm0 160H72a48 48 0 0 1-1.3-96 89.26 89.26 0 0 0-2.7 22 8 8 0 0 0 16 0 72 72 0 1 1 76 74Zm0-64a8 8 0 0 0 8-8V96a8 8 0 0 0-16 0v32a8 8 0 0 0 8 8Zm0 16a12 12 0 1 0 12 12 12 12 0 0 0-12-12Z" fill="' + p.primary + '"/>' +
    '</svg>';

  var reloadSvg =
    '<svg width="16" height="16" viewBox="0 0 256 256" fill="currentColor" aria-hidden="true">' +
      '<path d="M240 56v48a12 12 0 0 1-12 12h-48a12 12 0 0 1 0-24h19.16l-19.55-18.35a76 76 0 1 0 1.48 106.27 12 12 0 1 1 17.82 16.06 100 100 0 1 1-2.16-139.67L216 74.47V56a12 12 0 0 1 24 0Z"/>' +
    '</svg>';

  var copySvg =
    '<svg width="15" height="15" viewBox="0 0 256 256" fill="currentColor" aria-hidden="true">' +
      '<path d="M216 32H88a8 8 0 0 0-8 8v40H40a8 8 0 0 0-8 8v128a8 8 0 0 0 8 8h128a8 8 0 0 0 8-8v-40h40a8 8 0 0 0 8-8V40a8 8 0 0 0-8-8Zm-56 176H48V96h112Zm48-48h-32V88a8 8 0 0 0-8-8H96V48h112Z"/>' +
    '</svg>';

  fallback.innerHTML =
    '<div style="width:100%;max-width:420px;border-radius:24px;background:' + p.card +
      ';border:1px solid ' + p.cardBorder + ';padding:36px 28px;box-shadow:' + p.cardShadow +
      ';display:flex;flex-direction:column;align-items:center;box-sizing:border-box;">' +
      '<div style="position:relative;width:112px;height:112px;display:flex;align-items:center;justify-content:center;margin-bottom:24px;">' +
        '<span aria-hidden="true" style="position:absolute;inset:0;border-radius:9999px;border:1px dashed ' + p.ringDashed + ';"></span>' +
        '<span aria-hidden="true" style="position:absolute;inset:12px;border-radius:9999px;background:' + p.ringBg + ';border:1px solid ' + p.ringBorder + ';"></span>' +
        '<div style="position:relative;width:64px;height:64px;border-radius:16px;background:' + p.tileBg +
          ';border:1px solid ' + p.cardBorder + ';display:flex;align-items:center;justify-content:center;box-shadow:0 2px 8px rgba(0,0,0,0.08);">' +
          cloudWarningSvg +
        '</div>' +
      '</div>' +
      '<h2 style="font-size:20px;font-weight:600;letter-spacing:-0.015em;margin:0 0 8px 0;color:' + p.text + ';">Something went wrong</h2>' +
      '<p style="font-size:14px;color:' + p.muted + ';margin:0 0 24px 0;max-width:320px;line-height:1.55;">An unexpected issue occurred while starting TeleDrive. Reload to try again.</p>' +
      '<div style="display:flex;flex-wrap:wrap;align-items:center;justify-content:center;gap:10px;">' +
        '<button type="button" id="teledrive-fatal-reload" style="background:' + p.primary + ';color:' + p.primaryInk +
          ';border:none;height:40px;padding:0 20px;border-radius:9999px;font-size:13.5px;font-weight:600;cursor:pointer;display:inline-flex;align-items:center;gap:8px;">' +
          reloadSvg + '<span>Reload Application</span>' +
        '</button>' +
        (detailText
          ? '<button type="button" id="teledrive-fatal-copy" style="background:transparent;color:' + p.text +
            ';border:1px solid ' + p.secondaryBorder + ';height:40px;padding:0 16px;border-radius:9999px;font-size:13px;font-weight:500;cursor:pointer;display:inline-flex;align-items:center;gap:6px;">' +
            copySvg + '<span id="teledrive-fatal-copy-label">Copy details</span>' +
            '</button>'
          : '') +
      '</div>' +
      (detailText
        ? '<details style="width:100%;margin-top:22px;text-align:left;">' +
            '<summary style="font-size:12px;font-weight:500;color:' + p.muted + ';cursor:pointer;text-align:center;">Technical details</summary>' +
            '<pre id="teledrive-fatal-details" style="margin:10px 0 0 0;max-height:112px;overflow:auto;border-radius:12px;background:' + p.codeBg +
              ';border:1px solid ' + p.cardBorder + ';padding:10px 12px;font-size:11px;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;color:' + p.muted +
              ';white-space:pre-wrap;word-break:break-word;user-select:text;"></pre>' +
          '</details>'
        : '') +
    '</div>' +
    '<p style="margin:16px 0 0 0;font-size:12px;color:' + p.muted + ';opacity:0.85;">Your files in Telegram are safe and untouched.</p>';

  mountPoint.appendChild(fallback);

  if (detailText) {
    var detailsEl = document.getElementById('teledrive-fatal-details');
    if (detailsEl) {
      detailsEl.textContent = detailText;
    }
    var copyBtn = document.getElementById('teledrive-fatal-copy');
    var copyLabel = document.getElementById('teledrive-fatal-copy-label');
    if (copyBtn && copyLabel) {
      copyBtn.addEventListener('click', function () {
        if (navigator.clipboard && navigator.clipboard.writeText) {
          navigator.clipboard.writeText(detailText).then(function () {
            copyLabel.textContent = 'Copied';
            setTimeout(function () { copyLabel.textContent = 'Copy details'; }, 2000);
          });
        }
      });
    }
  }

  var reloadBtn = document.getElementById('teledrive-fatal-reload');
  if (reloadBtn) {
    reloadBtn.addEventListener('click', function () {
      window.location.reload();
    });
  }
}

// Global unhandled rejection handler - logs safely and never interrupts mounted UI
window.addEventListener('unhandledrejection', function (event) {
  console.warn('[TeleDrive Unhandled Rejection]', event.reason);
  if (!isRootMounted() && event && event.reason) {
    showFatalBootScreen(event.reason);
  }
  if (event && event.preventDefault) {
    event.preventDefault();
  }
});

// Fatal launch error fallback (capture=true also catches module script / preload load failures)
window.addEventListener('error', function (event) {
  if (event.target && event.target !== window) {
    var tag = event.target.tagName;
    var rel = event.target.rel;
    if (tag !== 'SCRIPT' && !(tag === 'LINK' && rel === 'modulepreload')) {
      return;
    }
    showFatalBootScreen('Failed to load startup script resource');
    return;
  }

  console.error('[TeleDrive Runtime Error]', event.error || event.message);
  if (!isRootMounted()) {
    showFatalBootScreen(event.error || event.message);
  }
}, true);

// Watchdog: if React has not mounted anything into #root after 10s, surface recovery UI instead of blank screen
(function startBootWatchdog() {
  var bootTimer = setTimeout(function () {
    if (!isRootMounted()) {
      showFatalBootScreen('Application boot timed out before React mounted');
    }
  }, 10000);

  function stopWatchdogIfMounted() {
    if (isRootMounted()) {
      clearTimeout(bootTimer);
      var existing = document.getElementById('teledrive-fatal-error');
      if (existing && existing.parentNode) {
        existing.parentNode.removeChild(existing);
      }
      return true;
    }
    return false;
  }

  var observer = typeof MutationObserver === 'function'
    ? new MutationObserver(function () {
        if (stopWatchdogIfMounted()) {
          observer.disconnect();
        }
      })
    : null;

  function attachObserver() {
    if (stopWatchdogIfMounted()) return;
    var root = document.getElementById('root');
    if (observer && root) {
      observer.observe(root, { childList: true });
    }
  }

  if (document.readyState === 'loading') {
    window.addEventListener('DOMContentLoaded', attachObserver, { once: true });
  } else {
    attachObserver();
  }
})();
