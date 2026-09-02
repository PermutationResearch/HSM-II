      (function() {
        const saved = localStorage.getItem('hsm_theme');
        const systemPrefersLight = window.matchMedia && window.matchMedia('(prefers-color-scheme: light)').matches;
        const theme = saved || (systemPrefersLight ? 'light' : 'dark');
        document.documentElement.setAttribute('data-theme', theme);
      })();
