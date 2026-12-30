(function () {
  var THEME_KEY = 'orvix-theme';
  var root = document.documentElement;
  var mq = window.matchMedia ? window.matchMedia('(prefers-color-scheme: light)') : null;
  var themeMeta = document.querySelector('meta[name="theme-color"]');

  function getSavedTheme() {
    try {
      var v = window.localStorage.getItem(THEME_KEY);
      return v === 'light' || v === 'dark' ? v : null;
    } catch (e) {
      return null;
    }
  }

  function applyTheme(theme, persist) {
    var next = theme === 'light' ? 'light' : 'dark';
    root.dataset.theme = next;
    if (themeMeta) themeMeta.setAttribute('content', next === 'light' ? '#f6f7f9' : '#050507');
    if (persist) {
      try { window.localStorage.setItem(THEME_KEY, next); } catch (e) {}
    }
    var btns = document.querySelectorAll('.theme-toggle');
    for (var i = 0; i < btns.length; i++) {
      var label = next === 'light' ? 'Switch to dark mode' : 'Switch to light mode';
      btns[i].setAttribute('aria-label', label);
      btns[i].setAttribute('title', label);
      btns[i].setAttribute('aria-pressed', next === 'light' ? 'true' : 'false');
    }
  }

  var initial = root.dataset.theme || getSavedTheme() || (mq && mq.matches ? 'light' : 'dark');
  applyTheme(initial, false);

  document.querySelectorAll('.theme-toggle').forEach(function (btn) {
    btn.addEventListener('click', function () {
      applyTheme(root.dataset.theme === 'light' ? 'dark' : 'light', true);
    });
  });

  if (mq) {
    var onSystemChange = function (e) {
      if (!getSavedTheme()) applyTheme(e.matches ? 'light' : 'dark', false);
    };
    if (mq.addEventListener) mq.addEventListener('change', onSystemChange);
    else if (mq.addListener) mq.addListener(onSystemChange);
  }

  // Mobile menu toggle + Escape & outside-click close + resize reset
  var menuBtn = document.querySelector('.menu-toggle');
  var navLinks = document.querySelector('.nav-links');
  if (menuBtn && navLinks) {
    var closeMenu = function () {
      navLinks.classList.remove('open');
      menuBtn.setAttribute('aria-expanded', 'false');
    };
    menuBtn.addEventListener('click', function (e) {
      e.stopPropagation();
      var open = navLinks.classList.toggle('open');
      menuBtn.setAttribute('aria-expanded', open ? 'true' : 'false');
    });
    navLinks.querySelectorAll('a').forEach(function (a) {
      a.addEventListener('click', closeMenu);
    });
    document.addEventListener('keydown', function (e) {
      if (e.key === 'Escape' && navLinks.classList.contains('open')) {
        closeMenu();
        menuBtn.focus();
      }
    });
    document.addEventListener('click', function (e) {
      if (navLinks.classList.contains('open') && !navLinks.contains(e.target) && !menuBtn.contains(e.target)) {
        closeMenu();
      }
    }, { passive: true });
    window.addEventListener('resize', function () {
      if (window.innerWidth > 820) closeMenu();
    }, { passive: true });
  }

  // Accessible command tab switcher (click + ArrowLeft/ArrowRight/Home/End)
  document.querySelectorAll('.terminal').forEach(function (group) {
    var tabs = Array.prototype.slice.call(group.querySelectorAll('.tab-btn'));
    if (!tabs.length) return;
    function activate(btn, focusTab) {
      var target = btn.getAttribute('data-tab');
      tabs.forEach(function (b) {
        var isActive = b === btn;
        b.classList.toggle('active', isActive);
        b.setAttribute('aria-selected', isActive ? 'true' : 'false');
        b.setAttribute('tabindex', isActive ? '0' : '-1');
      });
      group.querySelectorAll('.tab-panel').forEach(function (p) {
        p.classList.toggle('active', p.getAttribute('data-panel') === target);
      });
      if (focusTab) btn.focus();
    }
    tabs.forEach(function (btn, idx) {
      btn.addEventListener('click', function () { activate(btn, false); });
      btn.addEventListener('keydown', function (e) {
        var next = -1;
        if (e.key === 'ArrowRight') next = (idx + 1) % tabs.length;
        else if (e.key === 'ArrowLeft') next = (idx - 1 + tabs.length) % tabs.length;
        else if (e.key === 'Home') next = 0;
        else if (e.key === 'End') next = tabs.length - 1;
        if (next >= 0) {
          e.preventDefault();
          activate(tabs[next], true);
        }
      });
    });
  });

  // Live region for copy confirmation
  var live = document.createElement('div');
  live.className = 'sr-only';
  live.setAttribute('aria-live', 'polite');
  document.body.appendChild(live);

  function copyText(text) {
    if (!text) return Promise.reject();
    if (navigator.clipboard && navigator.clipboard.writeText) {
      return navigator.clipboard.writeText(text);
    }
    return new Promise(function (resolve, reject) {
      try {
        var ta = document.createElement('textarea');
        ta.value = text;
        ta.setAttribute('readonly', '');
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        var ok = document.execCommand('copy');
        document.body.removeChild(ta);
        ok ? resolve() : reject();
      } catch (err) {
        reject(err);
      }
    });
  }

  function wireCopy(btn, getText) {
    var timer = null;
    btn.addEventListener('click', function () {
      var text = getText();
      copyText(text).then(function () {
        if (timer) clearTimeout(timer);
        if (!btn.dataset.origLabel) btn.dataset.origLabel = btn.textContent;
        btn.textContent = 'Copied';
        btn.classList.add('copied');
        live.textContent = 'Copied to clipboard';
        timer = setTimeout(function () {
          btn.textContent = btn.dataset.origLabel;
          btn.classList.remove('copied');
        }, 1400);
      }).catch(function () {
        live.textContent = 'Copy failed';
      });
    });
  }

  document.querySelectorAll('.copy-btn').forEach(function (btn) {
    wireCopy(btn, function () {
      var pre = btn.parentElement.querySelector('pre');
      return pre ? pre.innerText.trim() : '';
    });
  });

  document.querySelectorAll('[data-copy]').forEach(function (btn) {
    wireCopy(btn, function () { return btn.getAttribute('data-copy') || ''; });
  });

  // Docs sidebar active highlight using cached offsets + rAF-throttled passive listeners
  var sideLinks = Array.prototype.slice.call(document.querySelectorAll('aside.docs-sidebar a[href^="#"]'));
  if (sideLinks.length) {
    var entries = sideLinks
      .map(function (a) {
        var id = a.getAttribute('href').slice(1);
        var el = id ? document.getElementById(id) : null;
        return el ? { a: a, el: el, top: 0 } : null;
      })
      .filter(Boolean);

    if (entries.length) {
      var measure = function () {
        var sy = window.scrollY;
        for (var i = 0; i < entries.length; i++) {
          entries[i].top = entries[i].el.getBoundingClientRect().top + sy;
        }
      };
      var ticking = false;
      var updateActive = function () {
        ticking = false;
        var pos = window.scrollY + 130;
        var current = entries[0];
        for (var i = 0; i < entries.length; i++) {
          if (entries[i].top <= pos) current = entries[i];
        }
        for (var j = 0; j < entries.length; j++) {
          entries[j].a.classList.toggle('active', entries[j] === current);
        }
      };
      var onScroll = function () {
        if (!ticking) {
          ticking = true;
          window.requestAnimationFrame(updateActive);
        }
      };
      var resizeTimer = null;
      var onResize = function () {
        if (resizeTimer) clearTimeout(resizeTimer);
        resizeTimer = setTimeout(function () { measure(); updateActive(); }, 120);
      };
      measure();
      updateActive();
      window.addEventListener('scroll', onScroll, { passive: true });
      window.addEventListener('resize', onResize, { passive: true });
    }
  }
})();
