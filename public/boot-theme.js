(function () {
    var mode = 'dark';
    try { mode = localStorage.getItem('mercury.colorMode') || 'dark'; } catch (e) {}
    var dark = true;
    if (mode === 'light') dark = false;
    else if (mode === 'system') {
        try { dark = window.matchMedia('(prefers-color-scheme: dark)').matches; } catch (e) {}
    }
    document.documentElement.classList.toggle('dark', dark);
    document.documentElement.dataset.splash = dark ? 'dark' : 'light';
})();
