(function () {
  const data = JSON.parse(document.getElementById("report-data").textContent);
  const order = ["speed", "memory", "reliability", "cycle", "loc"];
  const labels = {
    speed: "Speed × 0.40",
    memory: "Memory × 0.25",
    reliability: "Reliability × 0.15",
    cycle: "Cycle × 0.10",
    loc: "LoC × 0.10"
  };
  const axisNames = {
    speed: "Speed", memory: "Memory", reliability: "Reliability",
    cycle: "Cycle", loc: "LoC"
  };
  let activeLang = data.winner;
  let activeAxis = "score";

  const body = document.getElementById("receipt-body");
  const sum = document.getElementById("receipt-sum");
  const totalEl = document.getElementById("live-total");
  const langEl = document.getElementById("live-lang");
  const axisLive = document.getElementById("axis-live");
  const axisMeter = document.getElementById("axis-meter-fill");
  const chartHost = document.getElementById("rank-chart");

  function ranked() {
    return Object.keys(data.composite || {}).sort(
      (a, b) => data.composite[b].score - data.composite[a].score
    );
  }

  function paintReceipt(lang) {
    const c = data.composite[lang];
    if (!c || !body) return;
    body.innerHTML = order.map((k) => {
      const axis = c[k];
      const contrib = (c.contrib && c.contrib[k]) != null
        ? c.contrib[k]
        : (axis * (data.weights[k] || 0));
      return `<div class="receipt-row"><span>${labels[k]} (${axis.toFixed(1)})</span><span>${Number(contrib).toFixed(2)}</span></div>`;
    }).join("");
    if (sum) sum.textContent = Number(c.score).toFixed(2);
    if (totalEl) totalEl.textContent = Number(c.score).toFixed(1);
    const dn = (data.display && data.display[lang]) || lang;
    if (langEl) langEl.textContent = dn;
  }

  function paintAxisTile(axis) {
    if (!axisLive) return;
    if (axis === "score") {
      const w = data.display[data.winner] || data.winner;
      const sc = data.composite[data.winner];
      axisLive.textContent = w + " leads at " + (sc ? sc.score.toFixed(1) : "—");
      if (axisMeter) axisMeter.style.width = (sc ? Math.min(100, sc.score) : 0) + "%";
      return;
    }
    const winnerKey = (data.category && data.category[axis]) || null;
    const dn = winnerKey ? ((data.display && data.display[winnerKey]) || winnerKey) : "—";
    const c = winnerKey && data.composite[winnerKey];
    const val = c ? c[axis] : 0;
    axisLive.textContent = axisNames[axis] + " · " + dn + " · " + Number(val).toFixed(1);
    if (axisMeter) axisMeter.style.width = Math.min(100, Number(val) || 0) + "%";
  }

  function drawChart() {
    if (!chartHost) return;
    const langs = ranked();
    const h = Math.max(280, langs.length * 36 + 24);
    const w = 720;
    const labelW = 110;
    const valW = 48;
    const trackX = labelW;
    const trackW = w - labelW - valW - 16;
    let maxV = 1;
    langs.forEach((id) => {
      const c = data.composite[id];
      const v = activeAxis === "score" ? c.score : (c[activeAxis] || 0);
      if (v > maxV) maxV = v;
    });
    const rows = langs.map((id, i) => {
      const c = data.composite[id];
      const v = activeAxis === "score" ? c.score : (c[activeAxis] || 0);
      const y = 18 + i * 36;
      const bw = trackW * (v / maxV);
      const dn = (data.display && data.display[id]) || id;
      const cls = [
        "bar-fg",
        id === activeLang ? "is-winner" : "",
        activeAxis !== "score" && data.category && data.category[activeAxis] === id ? "is-winner" : "",
      ].filter(Boolean).join(" ");
      return `
        <g class="rank-row-svg" data-lang="${id}">
          <text x="0" y="${y + 12}">${dn}</text>
          <rect class="bar-bg" x="${trackX}" y="${y}" width="${trackW}" height="18"></rect>
          <rect class="${cls}" x="${trackX}" y="${y}" width="0" height="18" data-w="${bw.toFixed(1)}"></rect>
          <text x="${trackX + trackW + 8}" y="${y + 13}">${v.toFixed(1)}</text>
          <rect class="bar-hit" x="0" y="${y - 6}" width="${w}" height="30" data-lang="${id}" tabindex="0" role="button" aria-label="${dn}"></rect>
        </g>`;
    }).join("");
    chartHost.innerHTML = `<svg class="rank-svg" viewBox="0 0 ${w} ${h}" role="img" aria-label="Composite ranking chart" data-ui>${rows}</svg>`;
    requestAnimationFrame(() => {
      chartHost.querySelectorAll(".bar-fg").forEach((el) => {
        el.setAttribute("width", el.getAttribute("data-w") || "0");
      });
    });
    chartHost.querySelectorAll(".bar-hit").forEach((el) => {
      const go = () => selectLang(el.getAttribute("data-lang"));
      el.addEventListener("click", go);
      el.addEventListener("keydown", (ev) => {
        if (ev.key === "Enter" || ev.key === " ") { ev.preventDefault(); go(); }
      });
    });
  }

  function drawRadar(lang) {
    const host = document.getElementById("radar-chart");
    if (!host) return;
    const c = data.composite[lang];
    if (!c) return;
    const cx = 140, cy = 140, R = 100;
    const pts = order.map((k, i) => {
      const ang = (-Math.PI / 2) + (i / order.length) * Math.PI * 2;
      const r = R * Math.min(1, (c[k] || 0) / 100);
      return [cx + Math.cos(ang) * r, cy + Math.sin(ang) * r];
    });
    const axes = order.map((k, i) => {
      const ang = (-Math.PI / 2) + (i / order.length) * Math.PI * 2;
      const x2 = cx + Math.cos(ang) * R;
      const y2 = cy + Math.sin(ang) * R;
      const lx = cx + Math.cos(ang) * (R + 18);
      const ly = cy + Math.sin(ang) * (R + 18);
      return `<line class="axis" x1="${cx}" y1="${cy}" x2="${x2}" y2="${y2}"></line>
        <text x="${lx}" y="${ly}" text-anchor="middle" dominant-baseline="middle">${axisNames[k]}</text>`;
    }).join("");
    const poly = pts.map((p) => p.join(",")).join(" ");
    host.innerHTML = `<svg class="radar-svg" viewBox="0 0 280 280" data-ui aria-label="Axis radar for selected language">
      <circle class="axis" cx="${cx}" cy="${cy}" r="${R}"></circle>
      <circle class="axis" cx="${cx}" cy="${cy}" r="${R * 0.66}"></circle>
      <circle class="axis" cx="${cx}" cy="${cy}" r="${R * 0.33}"></circle>
      ${axes}
      <polygon class="poly" points="${poly}"></polygon>
    </svg>`;
  }

  function selectLang(lang) {
    if (!data.composite[lang]) return;
    activeLang = lang;
    paintReceipt(lang);
    drawRadar(lang);
    drawChart();
    document.querySelectorAll(".lang-line, .pick").forEach((el) => {
      el.classList.toggle("is-active", el.dataset.lang === lang);
    });
  }

  function selectAxis(axis) {
    activeAxis = axis;
    paintAxisTile(axis);
    drawChart();
    document.querySelectorAll(".cat-tile").forEach((el) => {
      el.classList.toggle("is-active", el.dataset.axis === axis);
    });
    document.querySelectorAll(".chart-toolbar button").forEach((el) => {
      el.classList.toggle("is-active", el.dataset.axis === axis);
    });
    // jump language to category winner when filtering an axis
    if (axis !== "score" && data.category && data.category[axis]) {
      selectLang(data.category[axis]);
    }
  }

  document.querySelectorAll(".lang-line, .pick").forEach((el) => {
    el.addEventListener("click", () => selectLang(el.dataset.lang));
  });
  document.querySelectorAll(".cat-tile").forEach((el) => {
    el.addEventListener("click", () => selectAxis(el.dataset.axis));
  });
  document.querySelectorAll(".chart-toolbar button").forEach((el) => {
    el.addEventListener("click", () => selectAxis(el.dataset.axis));
  });

  // FAQ
  const faqAnswer = document.getElementById("faq-answer");
  document.querySelectorAll("[data-faq]").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("[data-faq]").forEach((b) => b.classList.remove("is-active"));
      btn.classList.add("is-active");
      const i = Number(btn.dataset.faq);
      if (faqAnswer && data.faq[i]) faqAnswer.textContent = data.faq[i];
    });
  });

  // Matrix language filter (card + table column priority)
  const filterHost = document.getElementById("matrix-filter");
  if (filterHost) {
    const langs = ranked();
    filterHost.innerHTML = `<button type="button" class="is-active" data-show="all">All</button>` +
      langs.map((id) => `<button type="button" data-show="${id}">${(data.display && data.display[id]) || id}</button>`).join("");
    filterHost.querySelectorAll("button").forEach((btn) => {
      btn.addEventListener("click", () => {
        filterHost.querySelectorAll("button").forEach((b) => b.classList.remove("is-active"));
        btn.classList.add("is-active");
        const show = btn.dataset.show;
        document.querySelectorAll(".timing-card [data-lang-row]").forEach((row) => {
          row.hidden = show !== "all" && row.dataset.langRow !== show;
        });
        document.querySelectorAll("#timings-table [data-col]").forEach((cell) => {
          if (show === "all") { cell.hidden = false; return; }
          const col = cell.dataset.col;
          cell.hidden = col !== "algo" && col !== show;
        });
      });
    });
  }

  // Canvas race — moving picture of live scores
  const canvas = document.getElementById("score-race");
  if (canvas && canvas.getContext) {
    const ctx = canvas.getContext("2d");
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const cssW = canvas.clientWidth || 640;
    const langs = ranked();
    const cssH = Math.max(288, langs.length * 32 + 24);
    canvas.style.height = cssH + "px";
    canvas.width = cssW * dpr;
    canvas.height = cssH * dpr;
    ctx.scale(dpr, dpr);
    const max = Math.max(...langs.map((id) => data.composite[id].score), 1);
    let t0 = null;
    function frame(ts) {
      if (t0 == null) t0 = ts;
      const u = Math.min(1, (ts - t0) / 1600);
      const ease = 1 - Math.pow(1 - u, 3);
      ctx.clearRect(0, 0, cssW, cssH);
      ctx.fillStyle = "#050f16";
      ctx.fillRect(0, 0, cssW, cssH);
      langs.forEach((id, i) => {
        const y = 24 + i * 32;
        const sc = data.composite[id].score;
        const w = (cssW - 140) * (sc / max) * ease;
        ctx.fillStyle = id === activeLang ? "#ffffff" : "#ff7a1f";
        ctx.fillRect(120, y, w, 16);
        ctx.fillStyle = "#ffb07a";
        ctx.font = "500 14px Bricolage Grotesque, sans-serif";
        ctx.fillText((data.display && data.display[id]) || id, 8, y + 13);
        ctx.fillStyle = "#ffffff";
        ctx.fillText(sc.toFixed(1), 126 + w, y + 13);
      });
      if (u < 1) requestAnimationFrame(frame);
      else {
        // gentle pulse on winner bar
        let p = 0;
        function pulse() {
          p += 0.02;
          const pulseW = 4 + Math.sin(p) * 3;
          const id = langs[0];
          const sc = data.composite[id].score;
          const y = 24;
          const w = (cssW - 140) * (sc / max);
          ctx.fillStyle = "#ffffff";
          ctx.fillRect(120 + w, y, pulseW, 16);
          requestAnimationFrame(pulse);
        }
        if (!window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
          requestAnimationFrame(pulse);
        }
      }
    }
    requestAnimationFrame(frame);
  }

  selectLang(activeLang);
  selectAxis("score");
  const axisParam = new URLSearchParams(window.location.search).get("axis");
  if (axisParam && ["speed", "memory", "reliability", "cycle", "loc"].includes(axisParam)) {
    selectAxis(axisParam);
  }

  const io = new IntersectionObserver((entries) => {
    entries.forEach((e) => { if (e.isIntersecting) e.target.classList.add("in"); });
  }, { threshold: 0.12 });
  document.querySelectorAll("[data-reveal]").forEach((el) => io.observe(el));
})();
