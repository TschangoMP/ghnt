/* GHNT Crystal Liquid Glass — Pointer Specular Rim & Restrained 3D Physics
 *
 * Updates --mx / --my on [data-glass-specular] surfaces so the 1px Fresnel rim
 * catches physical ice light near the pointer, and optionally applies subtle
 * physical 3D perspective tilt (<= 3.5deg) on [data-glass-tilt] hero cards.
 * Automatically disabled under prefers-reduced-motion or coarse touch pointers.
 */
(function () {
  "use strict";

  const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
  const finePointer = window.matchMedia("(pointer: fine)");

  function bindGlass(root) {
    const scope = root || document;
    const surfaces = scope.querySelectorAll("[data-glass-specular], [data-glass-tilt]");
    surfaces.forEach((el) => {
      if (el.dataset.ghntGlassBound === "1") return;
      el.dataset.ghntGlassBound = "1";

      const isTilt = el.hasAttribute("data-glass-tilt");
      const maxTilt = Number(el.dataset.glassTilt) || 3.2;
      let rafId = 0;
      let lastEv = null;

      function apply() {
        rafId = 0;
        if (!lastEv) return;
        const rect = el.getBoundingClientRect();
        const x = lastEv.clientX - rect.left;
        const y = lastEv.clientY - rect.top;
        el.style.setProperty("--mx", x.toFixed(1) + "px");
        el.style.setProperty("--my", y.toFixed(1) + "px");
        el.style.setProperty("--glint", "1");

        if (isTilt && !reducedMotion.matches && finePointer.matches) {
          const nx = (x / Math.max(rect.width, 1)) * 2 - 1;
          const ny = (y / Math.max(rect.height, 1)) * 2 - 1;
          const rx = (-ny * maxTilt).toFixed(2) + "deg";
          const ry = (nx * maxTilt).toFixed(2) + "deg";
          el.style.setProperty("--rx", rx);
          el.style.setProperty("--ry", ry);
        }
      }

      el.addEventListener("pointermove", (ev) => {
        if (!finePointer.matches) return;
        lastEv = ev;
        if (!rafId) rafId = requestAnimationFrame(apply);
      });

      el.addEventListener("pointerleave", () => {
        if (rafId) {
          cancelAnimationFrame(rafId);
          rafId = 0;
        }
        lastEv = null;
        el.style.setProperty("--mx", "-999px");
        el.style.setProperty("--my", "-999px");
        el.style.setProperty("--glint", "0.45");
        if (isTilt) {
          el.style.setProperty("--rx", "0deg");
          el.style.setProperty("--ry", "0deg");
        }
      });
    });
  }

  window.GHNTGlass = { bind: bindGlass };
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", () => bindGlass(document));
  } else {
    bindGlass(document);
  }
})();
