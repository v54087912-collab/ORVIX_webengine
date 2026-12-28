(function () {
  // Mobile menu toggle + Escape close
  var menuBtn = document.querySelector('.menu-toggle');
  var navLinks = document.querySelector('.nav-links');
  if (menuBtn && navLinks) {
    var closeMenu = function () {
      navLinks.classList.remove('open');
      menuBtn.setAttribute('aria-expanded', 'false');
    };
    menuBtn.addEventListener('click', function () {
      var open = navLinks.classList.toggle('open');
      menuBtn.setAttribute('aria-expanded', open ? 'true' : 'false');
    });
    navLinks.querySelectorAll('a').forEach(function (a) {
      a.addEventListener('click', closeMenu);
    });
    document.addEventListener('keydown', function (e) {
      if (e.key === 'Escape') closeMenu();
    });
  }

  // Command tab switcher
  document.querySelectorAll('.tab-btn').forEach(function (btn) {
    btn.addEventListener('click', function () {
      var group = btn.closest('.terminal');
      var target = btn.getAttribute('data-tab');
      group.querySelectorAll('.tab-btn').forEach(function (b) { b.classList.remove('active'); });
      group.querySelectorAll('.tab-panel').forEach(function (p) { p.classList.remove('active'); });
      btn.classList.add('active');
      var panel = group.querySelector('[data-panel="' + target + '"]');
      if (panel) panel.classList.add('active');
    });
  });

  // Copy buttons
  function wireCopy(btn, getText) {
    btn.addEventListener('click', function () {
      var text = getText();
      if (!text || !navigator.clipboard) return;
      navigator.clipboard.writeText(text).then(function () {
        var orig = btn.textContent;
        btn.textContent = 'Copied';
        btn.classList.add('copied');
        setTimeout(function () {
          btn.textContent = orig;
          btn.classList.remove('copied');
        }, 1400);
      }).catch(function () {});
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

  // Lightweight rAF-throttled active section highlight for docs sidebar
  var sideLinks = Array.from(document.querySelectorAll('aside.docs-sidebar a[href^="#"]'));
  if (sideLinks.length) {
    var sections = sideLinks
      .map(function (a) { return document.querySelector(a.getAttribute('href')); })
      .filter(Boolean);
    var ticking = false;
    var updateActive = function () {
      ticking = false;
      var pos = window.scrollY + 130;
      var current = sections[0];
      for (var i = 0; i < sections.length; i++) {
        if (sections[i].offsetTop <= pos) current = sections[i];
      }
      sideLinks.forEach(function (a) {
        a.classList.toggle('active', Boolean(current && a.getAttribute('href') === '#' + current.id));
      });
    };
    window.addEventListener('scroll', function () {
      if (!ticking) {
        ticking = true;
        window.requestAnimationFrame(updateActive);
      }
    }, { passive: true });
    updateActive();
  }
})();
