// WEBSITE II interactions: compact nav, run walkthrough, carousel, plan tiers, reveals.
(function () {
  var reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  // Nav collapses into a centered pill once the hero scrolls away.
  var header = document.querySelector("[data-nav]");
  if (header) {
    var onScroll = function () {
      header.classList.toggle("is-compact", window.scrollY > 80);
    };
    onScroll();
    window.addEventListener("scroll", onScroll, { passive: true });
  }

  // Hero sky: dusk gradient with drifting cloud layers (WebGL); the CSS sky underneath is the fallback.
  var skyCanvas = document.querySelector("[data-sky]");
  if (skyCanvas) startSky(skyCanvas, reduceMotion);

  // Run demo film: plays while on screen; chapter tabs seek it and show progress.
  var video = document.querySelector("[data-demo-video]");
  var tabsWrap = document.querySelector(".hm-demo-tabs");
  if (video && tabsWrap) {
    var tabs = Array.prototype.slice.call(tabsWrap.querySelectorAll("[data-demo-tab]"));
    var toggle = tabsWrap.querySelector("[data-demo-toggle]");
    var starts = tabs.map(function (tab) {
      return parseFloat(tab.dataset.start) || 0;
    });
    var userPaused = reduceMotion;
    var inView = false;
    var raf = 0;

    // Some mobile browsers ignore media on video sources. Select the matching cut explicitly.
    var portrait = window.matchMedia("(max-width: 900px) and (orientation: portrait)");
    var sources = video.querySelectorAll("source");
    var landscapePoster = video.poster;
    var selectCut = function () {
      var source = sources[portrait.matches ? 0 : 1];
      if (!source) return;
      video.poster = portrait.matches ? video.dataset.posterPortrait : landscapePoster;
      video.src = source.src;
    };
    selectCut();
    if (reduceMotion) {
      video.removeAttribute("autoplay");
      video.pause();
    }

    var syncTabs = function () {
      var t = video.currentTime;
      var end = video.duration || 0;
      var idx = 0;
      starts.forEach(function (s, i) {
        if (t >= s) idx = i;
      });
      var from = starts[idx];
      var to = idx + 1 < starts.length ? starts[idx + 1] : end || from + 1;
      var progress = Math.max(0, Math.min(1, (t - from) / (to - from)));
      tabs.forEach(function (tab, i) {
        tab.setAttribute("aria-selected", i === idx ? "true" : "false");
        var fill = tab.querySelector(".hm-tab-fill");
        if (fill) fill.style.setProperty("--p", i === idx ? String(progress) : "0");
      });
    };
    // Progress follows the film every frame while it is on screen (seeks do not fire "play").
    var loop = function () {
      syncTabs();
      raf = inView ? requestAnimationFrame(loop) : 0;
    };
    var setUi = function () {
      tabsWrap.classList.toggle("is-paused", userPaused);
      if (toggle)
        toggle.setAttribute("aria-label", userPaused ? "Play the film" : "Pause the film");
    };
    var update = function () {
      if (!userPaused && inView) {
        var playing = video.play();
        if (playing && playing.catch)
          playing.catch(function () {
            userPaused = true;
            setUi();
          });
      } else {
        video.pause();
      }
      setUi();
    };
    var onCutChange = function () {
      var time = video.currentTime;
      selectCut();
      video.addEventListener(
        "loadedmetadata",
        function restoreTime() {
          video.currentTime = Math.min(time, video.duration || time);
          update();
        },
        { once: true },
      );
    };
    if (portrait.addEventListener) portrait.addEventListener("change", onCutChange);
    else if (portrait.addListener) portrait.addListener(onCutChange);
    video.addEventListener("seeked", syncTabs);
    video.addEventListener("loadedmetadata", syncTabs);
    tabs.forEach(function (tab, i) {
      tab.addEventListener("click", function () {
        video.currentTime = starts[i];
        syncTabs();
        update();
      });
    });
    if (toggle)
      toggle.addEventListener("click", function () {
        userPaused = !userPaused;
        update();
      });
    if ("IntersectionObserver" in window) {
      new IntersectionObserver(
        function (entries) {
          inView = entries[0].isIntersecting;
          if (inView && !raf) raf = requestAnimationFrame(loop);
          update();
        },
        { threshold: 0.25 },
      ).observe(video);
    } else {
      inView = true;
      update();
    }
    syncTabs();
  }

  // Channels carousel arrows.
  var track = document.querySelector("[data-carousel]");
  if (track) {
    var prev = document.querySelector("[data-carousel-prev]");
    var next = document.querySelector("[data-carousel-next]");
    var card = function () {
      var first = track.firstElementChild;
      return first ? first.getBoundingClientRect().width + 16 : 316;
    };
    var sync = function () {
      var max = track.scrollWidth - track.clientWidth - 2;
      if (prev) prev.disabled = track.scrollLeft <= 2;
      if (next) next.disabled = track.scrollLeft >= max;
    };
    if (prev)
      prev.addEventListener("click", function () {
        track.scrollBy({ left: -card(), behavior: reduceMotion ? "auto" : "smooth" });
      });
    if (next)
      next.addEventListener("click", function () {
        track.scrollBy({ left: card(), behavior: reduceMotion ? "auto" : "smooth" });
      });
    track.addEventListener("scroll", sync, { passive: true });
    window.addEventListener("resize", sync);
    sync();
  }

  // Plan tier toggles update price, unit, and the credits line.
  document.querySelectorAll("[data-plan]").forEach(function (plan) {
    var buttons = plan.querySelectorAll("[data-variant]");
    buttons.forEach(function (button) {
      button.addEventListener("click", function () {
        buttons.forEach(function (b) {
          b.setAttribute("aria-pressed", b === button ? "true" : "false");
        });
        var price = plan.querySelector("[data-price]");
        var unit = plan.querySelector("[data-unit]");
        var credits = plan.querySelector("[data-credits-line] span");
        if (price) price.textContent = button.dataset.monthly;
        if (unit) unit.textContent = button.dataset.unit;
        if (credits) credits.textContent = button.dataset.credits;
      });
    });
  });

  // Scroll reveals.
  var reveals = document.querySelectorAll(".hm-reveal");
  if (reduceMotion || !("IntersectionObserver" in window)) {
    reveals.forEach(function (el) {
      el.classList.add("is-in");
    });
  } else {
    var io = new IntersectionObserver(
      function (entries) {
        entries.forEach(function (entry) {
          if (entry.isIntersecting) {
            entry.target.classList.add("is-in");
            io.unobserve(entry.target);
          }
        });
      },
      { rootMargin: "0px 0px -8% 0px" },
    );
    reveals.forEach(function (el, i) {
      el.style.transitionDelay = (i % 4) * 70 + "ms";
      io.observe(el);
    });
  }
})();

function startSky(canvas, still) {
  var gl = canvas.getContext("webgl", {
    antialias: false,
    alpha: false,
    preserveDrawingBuffer: false,
  });
  if (!gl) return;
  var vert = "attribute vec2 p;void main(){gl_Position=vec4(p,0.,1.);}";
  var frag = [
    "precision mediump float;uniform vec2 r;uniform float t;",
    "float h(vec2 p){return fract(sin(dot(p,vec2(127.1,311.7)))*43758.5453);}",
    "float n(vec2 p){vec2 i=floor(p),f=fract(p);f=f*f*(3.-2.*f);",
    "return mix(mix(h(i),h(i+vec2(1.,0.)),f.x),mix(h(i+vec2(0.,1.)),h(i+vec2(1.,1.)),f.x),f.y);}",
    "float fbm(vec2 p){float v=0.,a=.5;for(int i=0;i<6;i++){v+=a*n(p);p=p*2.02+vec2(1.7,9.2);a*=.5;}return v;}",
    "void main(){",
    " vec2 uv=gl_FragCoord.xy/r;uv.y=1.-uv.y;float asp=r.x/r.y;",
    // Sky gradient: blue zenith, pale band, warm horizon, dusk floor.
    " vec3 col=mix(vec3(.19,.26,.42),vec3(.33,.41,.58),smoothstep(0.,.26,uv.y));",
    " col=mix(col,vec3(.35,.39,.55),smoothstep(.26,.42,uv.y));",
    " col=mix(col,vec3(.62,.46,.52),smoothstep(.42,.58,uv.y));",
    " col=mix(col,vec3(.80,.56,.50),smoothstep(.55,.63,uv.y)*(1.-smoothstep(.63,.74,uv.y)));",
    " col=mix(col,vec3(.36,.33,.43),smoothstep(.66,.82,uv.y));",
    " col=mix(col,vec3(.07,.07,.09),smoothstep(.82,1.,uv.y));",
    // Soft sun haze, upper right.
    " vec2 sd=(uv-vec2(.84,.18))*vec2(asp,1.);col+=vec3(.42,.43,.48)*exp(-dot(sd,sd)*6.)*.6*clamp(asp-.4,0.,1.);",
    // Stratus clouds: horizontally stretched, domain-warped noise drifting left to right.
    " vec2 q=vec2(uv.x*asp*1.1+t*.008,uv.y*6.);",
    " float w=fbm(q*.55+vec2(t*.012,0.));float c=fbm(q+w*1.1);",
    " float band=smoothstep(.06,.36,uv.y)*(1.-smoothstep(.62,.86,uv.y));",
    " float m=smoothstep(.48,.78,c)*band;",
    " vec3 lit=mix(vec3(.66,.70,.80),vec3(.92,.66,.58),smoothstep(.38,.66,uv.y));",
    " col=mix(col,lit*(.72+.3*c),m*.55);",
    // Darker underside wisps near the horizon.
    " float u=smoothstep(.55,.82,fbm(q*1.6+vec2(3.1,-t*.01)))*smoothstep(.5,.78,uv.y)*(1.-smoothstep(.86,1.,uv.y));",
    " col=mix(col,vec3(.18,.17,.24),u*.4);",
    " col+=(h(gl_FragCoord.xy+fract(t))-.5)*.02;",
    " gl_FragColor=vec4(col,1.);}",
  ].join("\n");
  function shader(type, src) {
    var s = gl.createShader(type);
    gl.shaderSource(s, src);
    gl.compileShader(s);
    return gl.getShaderParameter(s, gl.COMPILE_STATUS) ? s : null;
  }
  var vs = shader(gl.VERTEX_SHADER, vert);
  var fs = shader(gl.FRAGMENT_SHADER, frag);
  if (!vs || !fs) return;
  var prog = gl.createProgram();
  gl.attachShader(prog, vs);
  gl.attachShader(prog, fs);
  gl.linkProgram(prog);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) return;
  gl.useProgram(prog);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  var loc = gl.getAttribLocation(prog, "p");
  gl.enableVertexAttribArray(loc);
  gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
  var uRes = gl.getUniformLocation(prog, "r");
  var uTime = gl.getUniformLocation(prog, "t");

  // Clouds are soft, so render below device resolution and let CSS scale it up.
  var scale = Math.min(window.devicePixelRatio || 1, 2) * 0.5;
  function resize() {
    var w = Math.max(1, Math.round(canvas.clientWidth * scale));
    var hgt = Math.max(1, Math.round(canvas.clientHeight * scale));
    if (canvas.width !== w || canvas.height !== hgt) {
      canvas.width = w;
      canvas.height = hgt;
      gl.viewport(0, 0, w, hgt);
    }
  }
  var start = performance.now() - 40000;
  var visible = true;
  var raf = 0;
  var last = 0;
  function draw(now) {
    raf = 0;
    if (!visible) return;
    if (!still) raf = requestAnimationFrame(draw);
    if (now - last < 33) return; // ~30 fps is plenty for drifting clouds
    last = now;
    resize();
    gl.uniform2f(uRes, canvas.width, canvas.height);
    gl.uniform1f(uTime, (now - start) / 1000);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    canvas.classList.add("is-ready");
  }
  function kick() {
    if (!raf) raf = requestAnimationFrame(draw);
  }
  window.addEventListener("resize", function () {
    last = 0;
    kick();
  });
  if ("IntersectionObserver" in window) {
    new IntersectionObserver(function (entries) {
      visible = entries[0].isIntersecting;
      if (visible) kick();
    }).observe(canvas);
  }
  kick();
}
