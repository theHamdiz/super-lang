(function () {
  const io = new IntersectionObserver((entries) => {
    entries.forEach((e) => {
      if (e.isIntersecting) {
        e.target.classList.add("in");
        const delayKids = e.target.querySelectorAll(":scope > [data-reveal], :scope [data-stagger] > *");
        delayKids.forEach((kid, i) => {
          kid.style.transitionDelay = (i * 70) + "ms";
          kid.classList.add("in");
        });
      }
    });
  }, { threshold: 0.12 });
  document.querySelectorAll("[data-reveal]").forEach((el) => io.observe(el));
})();
(function () {
  document.querySelectorAll("[data-copy-target]").forEach((btn) => {
    const label = btn.textContent || "Copy";
    btn.addEventListener("click", () => {
      const id = btn.getAttribute("data-copy-target");
      const el = id ? document.getElementById(id) : null;
      if (!el) return;
      const text = el.textContent || "";
      const done = () => {
        btn.textContent = "Copied";
        setTimeout(() => { btn.textContent = label; }, 1800);
      };
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).then(done).catch(() => {
          window.prompt("Copy install command", text);
        });
      } else {
        window.prompt("Copy install command", text);
      }
    });
  });
})();
