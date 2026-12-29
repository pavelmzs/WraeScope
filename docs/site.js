// Живая сцена с согласованным скролл/мышь параллаксом, показ программы и интерактивные примеры.
// Без скриптов сайт остаётся полностью рабочим.
{
const $ = (s, r = document) => r.querySelector(s), $$ = (s, r = document) => [...r.querySelectorAll(s)];
const reduce = matchMedia('(prefers-reduced-motion: reduce)');
const narrow = matchMedia('(max-width: 980px)');
let moving = !reduce.matches;
const wait = ms => new Promise(r => setTimeout(r, ms));
const seen = (el, fn, k) => new IntersectionObserver((e, o) => { if (e.at(-1).isIntersecting) { o.disconnect(); fn(); } }, { threshold: k }).observe(el);
const rnd = (a, b) => a + Math.random() * (b - a);
const clamp = (v, a, b) => Math.max(a, Math.min(b, v));

// Спрайты свечения для частиц и пламени
function sprite(size, stops) {
  const c = document.createElement('canvas'); c.width = c.height = size;
  const g = c.getContext('2d'), q = g.createRadialGradient(size / 2, size / 2, 0, size / 2, size / 2, size / 2);
  stops.forEach(([p, v]) => q.addColorStop(p, v)); g.fillStyle = q; g.fillRect(0, 0, size, size);
  return c;
}
const MOTE = sprite(32, [[0, 'rgba(255,234,175,1)'], [.32, 'rgba(255,200,110,.55)'], [1, 'rgba(255,148,50,0)']]);
const GLOW = sprite(128, [[0, 'rgba(255,188,92,.65)'], [.3, 'rgba(232,126,44,.22)'], [1, 'rgba(180,76,22,0)']]);
const FLAME = sprite(96, [[0, 'rgba(255,244,200,.95)'], [.28, 'rgba(255,176,68,.55)'], [.65, 'rgba(220,96,28,.18)'], [1, 'rgba(180,50,10,0)']]);

// Глобальный указатель мыши (без искусственного авто-качания)
const pointer = { x: 0, y: 0, px: -9999, py: -9999, active: false };
addEventListener('pointermove', e => {
  if (e.pointerType !== 'mouse') return;
  pointer.x = e.clientX / innerWidth * 2 - 1;
  pointer.y = e.clientY / innerHeight * 2 - 1;
  pointer.px = e.clientX;
  pointer.py = e.clientY;
  pointer.active = true;
}, { passive: true });
addEventListener('pointerleave', () => { pointer.active = false; pointer.x = 0; pointer.y = 0; pointer.px = pointer.py = -9999; }, { passive: true });

// Вычисляем точный прямоугольник нарисованной background-size: cover сцены
// с учётом её translate3d/scale, чтобы факелы и лучи НИКОГДА не съезжали
function coverRect(cw, ch, iw, ih, posX, posY, tx, ty, scale) {
  const s = Math.max(cw / iw, ch / ih) * scale;
  const dw = iw * s, dh = ih * s;
  const baseL = (cw - dw) * posX, baseT = (ch - dh) * posY;
  return { x: baseL + tx, y: baseT + ty, w: dw, h: dh };
}

// ---------- Конфигурация двух сцен (координаты 1344x756 измерены по реальным факелам) ----------
const HERO_CFG = {
  iw: 1344, ih: 756, posX: 0.62, posY: 0.52,
  overscanX: 0.05, overscanY: 0.08, scale: 1.06,
  mouseX: 16, mouseY: 9, scrollY: 38,
  portal: [0.71, 0.43],
  torches: [
    [0.465, 0.501, 0.95], [0.558, 0.528, 1.05], [0.660, 0.585, 0.65],
    [0.708, 0.612, 0.52], [0.735, 0.651, 0.45], [0.837, 0.516, 1.1], [0.903, 0.472, 0.95]
  ]
};
const GATE_CFG = {
  iw: 1344, ih: 756, posX: 0.50, posY: 0.50,
  overscanX: 0.05, overscanY: 0.08, scale: 1.06,
  mouseX: 14, mouseY: 8, scrollY: 34,
  portal: [0.501, 0.49],
  torches: [
    [0.337, 0.618, 1.15], [0.402, 0.628, 0.85],
    [0.598, 0.631, 0.85], [0.660, 0.615, 1.15]
  ]
};

let quality = 1;

class Scene {
  constructor(root, cfg) {
    this.root = root; this.cfg = cfg;
    this.plate = $('.plate', root);
    this.cv = $('.fx', root);
    this.g = this.cv.getContext('2d');
    this.mx = 0; this.my = 0; this.sy = 0;
    this.t = Math.random() * 40;
    this.flash = 0;
    this.sparks = [];
    this.visible = false;
    this.rays = Array.from({ length: 10 }, (_, i) => ({
      a: Math.PI / 2 + (i - 4.5) * 0.14 + rnd(-0.04, 0.04),
      w: rnd(0.025, 0.058), s: rnd(0.14, 0.34), p: rnd(0, 7), o: rnd(0.07, 0.16)
    }));
    this.size();
    new ResizeObserver(() => { this.size(); this.draw(0); }).observe(root);
    new IntersectionObserver(e => { this.visible = e.at(-1).isIntersecting; wake(); }, { rootMargin: '120px' }).observe(root);
  }
  size() {
    const r = this.cv.getBoundingClientRect();
    this.w = Math.max(1, r.width); this.h = Math.max(1, r.height);
    const d = Math.min(devicePixelRatio || 1, 1.5) * quality;
    this.d = d;
    this.cv.width = Math.round(this.w * d);
    this.cv.height = Math.round(this.h * d);
    const count = Math.round(clamp(42 + this.w * this.h / 18000, 42, 115) * quality);
    this.motes = Array.from({ length: count }, () => this.makeMote({}));
  }
  makeMote(m) {
    return Object.assign(m, {
      x: rnd(0, this.w), y: rnd(0, this.h),
      z: rnd(0.45, 1.75), r: rnd(1.8, 4.8),
      vx: 0, vy: 0, up: rnd(10, 30), p: rnd(0, 7), s: rnd(0.5, 1.6)
    });
  }
  burst() {
    this.flash = 1;
    const rect = this.cv.getBoundingClientRect();
    const drop = $('.drop', this.root);
    let ox = this.w * 0.62, oy = this.h * 0.5;
    if (drop && drop.offsetParent) {
      const dr = drop.getBoundingClientRect();
      ox = dr.left - rect.left + dr.width / 2;
      oy = dr.top - rect.top + dr.height / 2;
    }
    for (let i = 0; i < 48; i++) {
      const ang = rnd(0, Math.PI * 2), spd = rnd(65, 360);
      this.sparks.push({ x: ox, y: oy, vx: Math.cos(ang) * spd, vy: Math.sin(ang) * spd - 90, r: rnd(2.2, 6.2), l: 1, f: rnd(0.45, 1.05) });
    }
  }
  scrollProgress() {
    const r = this.root.getBoundingClientRect();
    const vh = innerHeight || 800;
    // 0 когда центр секции в центре экрана, -1..+1 при прокрутке мимо
    const center = r.top + r.height / 2;
    return clamp((vh / 2 - center) / ((vh + r.height) / 2), -1, 1);
  }
  draw(dt) {
    const { g, cfg, w, h, d } = this;
    this.t += dt;
    const t = this.t;
    const ease = dt > 0 ? 1 - Math.exp(-dt * 5.5) : 1;
    const targetX = moving ? pointer.x : 0;
    const targetY = moving ? pointer.y : 0;
    const targetScroll = moving ? this.scrollProgress() : 0;
    this.mx += (targetX - this.mx) * ease;
    this.my += (targetY - this.my) * ease;
    this.sy += (targetScroll - this.sy) * ease;

    // Ограничиваем сдвиг строго внутри запаса overscan — края никогда не обнажаются
    const maxOX = w * cfg.overscanX * 0.85, maxOY = h * cfg.overscanY * 0.85;
    const tx = clamp(-this.mx * cfg.mouseX, -maxOX, maxOX);
    const ty = clamp(-this.my * cfg.mouseY + this.sy * cfg.scrollY, -maxOY, maxOY);
    this.plate.style.transform = `translate3d(${tx.toFixed(2)}px,${ty.toFixed(2)}px,0) scale(${cfg.scale})`;

    // Координаты фонового изображения (точно совпадают с CSS .plate)
    const oxW = w * cfg.overscanX, oyH = h * cfg.overscanY;
    const box = coverRect(w + oxW * 2, h + oyH * 2, cfg.iw, cfg.ih, cfg.posX, cfg.posY, tx - oxW, ty - oyH, cfg.scale);
    const px = u => box.x + box.w * u;
    const py = v => box.y + box.h * v;

    g.setTransform(d, 0, 0, d, 0, 0);
    g.clearRect(0, 0, w, h);
    this.flash = Math.max(0, this.flash - dt * 1.8);

    // 1. Объёмные лучи света из портала
    const pX = px(cfg.portal[0]), pY = py(cfg.portal[1]);
    g.save();
    g.globalCompositeOperation = 'lighter';
    const rayLen = Math.max(box.w, box.h) * 0.56;
    const grad = g.createRadialGradient(pX, pY, 8, pX, pY, rayLen);
    grad.addColorStop(0, 'rgba(255,222,150,.85)');
    grad.addColorStop(0.5, 'rgba(255,168,72,.28)');
    grad.addColorStop(1, 'rgba(255,130,40,0)');
    g.fillStyle = grad;
    for (const r of this.rays) {
      const a = r.a + Math.sin(t * r.s + r.p) * 0.06;
      g.globalAlpha = r.o * (0.6 + 0.4 * Math.sin(t * r.s * 1.6 + r.p)) + this.flash * 0.08;
      g.beginPath();
      g.moveTo(pX, pY);
      g.lineTo(pX + Math.cos(a - r.w) * rayLen, pY + Math.sin(a - r.w) * rayLen);
      g.lineTo(pX + Math.cos(a + r.w) * rayLen, pY + Math.sin(a + r.w) * rayLen);
      g.closePath();
      g.fill();
    }
    // Дыхание света в глубине арки
    const bloomR = Math.min(w, h) * 0.52;
    g.globalAlpha = 0.22 + 0.05 * Math.sin(t * 0.85) + this.flash * 0.35;
    g.drawImage(GLOW, pX - bloomR, pY - bloomR, bloomR * 2, bloomR * 2);

    // 2. Живые блики огня строго на реальных факелах/жаровнях
    const unit = Math.max(26, box.w * 0.055);
    cfg.torches.forEach(([u, v, k], i) => {
      const fx = px(u), fy = py(v);
      const flick = Math.sin(t * 8.4 + i * 2.3) * 0.45 + Math.sin(t * 14.1 + i * 4.1) * 0.28 + Math.sin(t * 3.1 + i) * 0.27;
      const halo = unit * k * (1.75 + flick * 0.22);
      g.globalAlpha = 0.48 + flick * 0.14;
      g.drawImage(GLOW, fx - halo, fy - halo, halo * 2, halo * 2);
      const core = unit * k * (0.42 + flick * 0.08);
      g.globalAlpha = 0.62 + flick * 0.2;
      g.drawImage(FLAME, fx - core, fy - core * 1.15, core * 2, core * 2);
    });

    // 3. Многослойная пыль и угли с глубинным параллаксом и точным отталкиванием от курсора
    const rect = this.cv.getBoundingClientRect();
    const curX = pointer.active ? pointer.px - rect.left : -9999;
    const curY = pointer.active ? pointer.py - rect.top : -9999;
    for (const m of this.motes) {
      // Глубина: ближние частицы реагируют на скролл и мышь сильнее
      const mdx = m.x - curX, mdy = m.y - curY, d2 = mdx * mdx + mdy * mdy;
      if (d2 < 22500 && d2 > 4) {
        const f = (1 - d2 / 22500) * 260 * dt / Math.sqrt(d2);
        m.vx += mdx * f; m.vy += mdy * f;
      }
      const damp = Math.exp(-dt * 2.2);
      m.vx *= damp; m.vy *= damp;
      m.x += (Math.sin(t * 0.45 + m.p) * 12 * m.z + m.vx) * dt;
      m.y += (m.vy - m.up * m.z) * dt;
      if (m.y < -12) { this.makeMote(m); m.y = h + 10; }
      if (m.x < -12) m.x = w + 10;
      if (m.x > w + 12) m.x = -10;

      const drawX = m.x + tx * (m.z * 0.75);
      const drawY = m.y + ty * (m.z * 0.45);
      const distLight = Math.hypot(drawX - pX, drawY - pY);
      const lit = clamp(1 - distLight / (Math.max(w, h) * 0.68), 0.14, 1);
      g.globalAlpha = lit * (0.45 + 0.55 * Math.sin(t * m.s + m.p)) * 0.9;
      const rad = m.r * (0.7 + m.z * 0.55);
      g.drawImage(MOTE, drawX - rad, drawY - rad, rad * 2, rad * 2);
    }

    // 4. Искры при нажатии Alt+E
    this.sparks = this.sparks.filter(s => (s.l -= dt / s.f) > 0);
    for (const s of this.sparks) {
      s.x += s.vx * dt; s.y += s.vy * dt; s.vy += 320 * dt;
      s.vx *= Math.exp(-dt * 1.6);
      g.globalAlpha = s.l;
      const r = s.r * (0.4 + s.l * 0.6);
      g.drawImage(MOTE, s.x - r, s.y - r, r * 2, r * 2);
    }
    g.restore();
  }
}

const scenes = [
  new Scene($('.hero-band'), HERO_CFG),
  new Scene($('.end'), GATE_CFG)
];

// Лёгкий скролл-параллакс для фоновых фактур секций (#expedition, #lots)
const texPlates = $$('.exp .bg-plate, .lots .bg-plate').map(el => ({
  el, host: el.parentElement, cur: 0
}));
function updateTextures(dt) {
  const ease = dt > 0 ? 1 - Math.exp(-dt * 7) : 1;
  const vh = innerHeight || 800;
  for (const p of texPlates) {
    const r = p.host.getBoundingClientRect();
    if (r.bottom < -120 || r.top > vh + 120) continue;
    const progress = clamp((vh / 2 - (r.top + r.height / 2)) / ((vh + r.height) / 2), -1, 1);
    const target = moving ? progress * 28 : 0;
    p.cur += (target - p.cur) * ease;
    p.el.style.transform = `translate3d(0,${p.cur.toFixed(2)}px,0) scale(1.06)`;
  }
}

let frame = 0, last = 0, slow = 0, scrollKick = 0;
function tick(now) {
  frame = 0;
  const dt = Math.min(0.05, Math.max(0, (now - last) / 1000));
  last = now;
  const live = scenes.filter(s => s.visible);
  live.forEach(s => s.draw(dt));
  updateTextures(dt);

  slow = Math.max(0, slow + (dt > 0.032 ? 1 : -1));
  if (slow > 45 && quality > 0.55) { quality *= 0.72; slow = 0; scenes.forEach(s => s.size()); }

  if ((live.length || scrollKick > 0) && moving && !document.hidden) {
    scrollKick = Math.max(0, scrollKick - dt);
    frame = requestAnimationFrame(tick);
  }
}
function wake(kick = 0) {
  scrollKick = Math.max(scrollKick, kick);
  if (!frame && moving && !document.hidden) { last = performance.now(); frame = requestAnimationFrame(tick); }
}
addEventListener('scroll', () => wake(0.35), { passive: true });
document.addEventListener('visibilitychange', () => wake());

// ---------- Показ программы в Hero ----------
const stage = $('.stage'), win = $('.win'), roll = $('.roll'), cur = $('.cur'), drop = $('.drop'), keys = $('.keys');
const caps = [$$('kbd', keys), $$('.combo kbd')];
for (const [cls, src, w, h] of [['wait', 'img/window-wait.webp', 1092, 414], ['open', 'img/window-lot.webp', 1092, 1383]]) {
  const i = new Image(w, h); i.className = cls; i.alt = ''; i.src = src; roll.append(i);
}
let run = 0, inView = false, at = [-0.08, 1.36];
new IntersectionObserver(e => { inView = e.at(-1).isIntersecting; }, { threshold: 0.25 }).observe(stage);
const press = (i, on) => caps.forEach(c => c[i].classList.toggle('down', on));
const calm = () => {
  win.className = 'win'; win.dataset.on = '';
  drop.classList.remove('hot'); keys.classList.remove('on');
  press(0, false); press(1, false); cur.getAnimations().forEach(a => a.cancel());
};
function fly(x, y, ms, show = 1) {
  const w = stage.clientWidth, p = ([a, b]) => `translate(${a * w}px,${b * w}px)`, from = at; at = [x, y];
  const mid = [(from[0] + x) / 2 + 0.04, (from[1] + y) / 2 - 0.05];
  return cur.animate([{ transform: p(from) }, { transform: p(mid), offset: 0.5 }, { transform: p(at), opacity: show }], { duration: ms, easing: 'cubic-bezier(.45,0,.2,1)', fill: 'forwards' });
}
async function show(fast) {
  const id = ++run, ok = async ms => { await wait(ms); while (id === run && moving && ((!inView && !fast) || document.hidden)) await wait(300); return id === run; };
  calm(); if (moving) win.classList.add('off');
  if (!moving) return;
  do {
    win.classList.add('off'); win.classList.remove('lot');
    if (!fast) {
      at = [-0.08, 1.36]; cur.style.opacity = 0;
      if (!await ok(480)) return;
      cur.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 240, fill: 'forwards' });
      // Курсор прилетает ровно в центр плашки «Большой меч» при любой ширине экрана
      const sr = stage.getBoundingClientRect(), dr = drop.getBoundingClientRect(), sw = Math.max(1, sr.width);
      const tx = dr.width ? (dr.left - sr.left + dr.width / 2) / sw : -0.24;
      const ty = dr.height ? (dr.top - sr.top + dr.height * 0.62) / sw : 0.90;
      fly(tx, ty, 880);
      if (!await ok(820)) return;
    }
    drop.classList.add('hot'); keys.classList.add('on');
    if (!await ok(fast ? 60 : 400)) return;
    press(0, true); if (!await ok(fast ? 90 : 180)) return;
    press(1, true); if (!await ok(130)) return;
    scenes[0].burst(); win.classList.add('busy'); win.classList.remove('off');
    if (!await ok(240)) return;
    press(0, false); press(1, false);
    if (!await ok(860)) return;
    win.classList.remove('busy'); keys.classList.remove('on'); drop.classList.remove('hot');
    fast = false;
    if (!await ok(2600)) return;
    fly(0.3, 1.475, 980); if (!await ok(1120)) return;
    win.classList.add('lot'); if (!await ok(500)) return;
    fly(0.62, 1.3, 1150, 0); if (!await ok(6000)) return;
    win.classList.remove('lot'); if (!await ok(5200)) return;
  } while (moving);
}
$('.combo').addEventListener('click', () => {
  if (narrow.matches) win.scrollIntoView({ behavior: moving ? 'smooth' : 'auto', block: 'center' });
  show(true);
});
addEventListener('keydown', e => {
  if (e.altKey && e.code === 'KeyE' && !e.repeat) {
    e.preventDefault();
    scrollTo({ top: 0, behavior: moving ? 'smooth' : 'auto' });
    show(true);
  }
});

// ---------- Экспедиция: чистая книга «Рунотворческие комбинации» + поочерёдный pop цен ----------
const expDemo = $('.exp-demo');
const expBookImg = $('.book-img', expDemo), expOvImg = $('.ov-img', expDemo);
const expBookWrap = $('.exp-book', expDemo), expPillLayer = $('.pill-layer', expDemo);
const expScan = $('.scan-line', expDemo), expCur = $('.demo-cur', expDemo);
const expKeys = $$('.demo-keys kbd', expDemo);
const EXP_SETS = {
  jackpot: {
    clean: 'img/demo/exp-jackpot-clean.webp', ov: 'img/demo/exp-jackpot-ov.webp', ovH: 260,
    ovAlt: 'Окно WraeScope: Награды экспедиции — Совершенный расплав, Триумф Серли 1 div, Сидерий Утреда 229 ex',
    pills: [
      { src: 'img/demo/pill-jackpot-0.webp', l: 89.542, t: 23.894, w: 9.641, h: 5.015, y: 26.4 },
      { src: 'img/demo/pill-jackpot-1.webp', l: 89.706, t: 36.726, w: 9.477, h: 4.425, y: 38.94 },
      { src: 'img/demo/pill-jackpot-2.webp', l: 89.706, t: 49.115, w: 9.477, h: 4.425, y: 51.33 },
      { src: 'img/demo/pill-jackpot-3.webp', l: 89.706, t: 61.652, w: 9.477, h: 4.425, y: 63.86 },
      { src: 'img/demo/pill-jackpot-4.webp', l: 89.706, t: 74.041, w: 9.477, h: 4.425, y: 76.25 },
      { src: 'img/demo/pill-jackpot-5.webp', l: 89.706, t: 86.578, w: 9.477, h: 4.425, y: 88.79 }
    ]
  },
  chaos: {
    clean: 'img/demo/exp-chaos-clean.webp', ov: 'img/demo/exp-chaos-ov.webp', ovH: 355,
    ovAlt: 'Окно WraeScope: Награды экспедиции — 2× Сфера хаоса 40,6 ex и расчёт цены за штуку',
    pills: [
      { src: 'img/demo/pill-chaos-0.webp', l: 89.706, t: 18.289, w: 9.477, h: 4.425, y: 20.5 },
      { src: 'img/demo/pill-chaos-1.webp', l: 89.542, t: 25.221, w: 9.641, h: 5.162, y: 27.8 },
      { src: 'img/demo/pill-chaos-2.webp', l: 89.706, t: 33.038, w: 9.477, h: 4.425, y: 35.25 },
      { src: 'img/demo/pill-chaos-3.webp', l: 89.706, t: 40.413, w: 9.477, h: 4.425, y: 42.63 },
      { src: 'img/demo/pill-chaos-4.webp', l: 89.706, t: 47.64,  w: 9.477, h: 4.425, y: 49.85 },
      { src: 'img/demo/pill-chaos-5.webp', l: 89.706, t: 55.015, w: 9.477, h: 4.425, y: 57.23 },
      { src: 'img/demo/pill-chaos-6.webp', l: 89.706, t: 62.242, w: 9.477, h: 4.425, y: 64.45 },
      { src: 'img/demo/pill-chaos-7.webp', l: 89.706, t: 69.469, w: 9.477, h: 4.425, y: 71.68 },
      { src: 'img/demo/pill-chaos-8.webp', l: 89.706, t: 76.696, w: 9.477, h: 4.425, y: 78.91 },
      { src: 'img/demo/pill-chaos-9.webp', l: 89.706, t: 83.923, w: 9.477, h: 4.425, y: 86.14 }
    ]
  },
  armor: {
    clean: 'img/demo/exp-armor-clean.webp', ov: 'img/demo/exp-armor-ov.webp', ovH: 285,
    ovAlt: 'Окно WraeScope: Награды экспедиции — 6× Деталь доспеха 15,2 ex и резцы чародея',
    pills: [
      { src: 'img/demo/pill-armor-0.webp', l: 89.706, t: 18.289, w: 9.477, h: 4.425, y: 20.5 },
      { src: 'img/demo/pill-armor-1.webp', l: 89.706, t: 25.811, w: 9.477, h: 4.425, y: 28.02 },
      { src: 'img/demo/pill-armor-2.webp', l: 89.542, t: 32.596, w: 9.641, h: 5.162, y: 35.18 },
      { src: 'img/demo/pill-armor-3.webp', l: 89.706, t: 40.118, w: 9.477, h: 4.425, y: 42.33 },
      { src: 'img/demo/pill-armor-4.webp', l: 89.706, t: 47.493, w: 9.477, h: 4.425, y: 49.71 },
      { src: 'img/demo/pill-armor-5.webp', l: 89.706, t: 54.867, w: 9.477, h: 4.425, y: 57.08 }
    ]
  }
};
function mountPills(set, showNow = false) {
  expPillLayer.innerHTML = '';
  return set.pills.map(p => {
    const img = document.createElement('img');
    img.src = p.src; img.alt = ''; img.className = 'exp-pill' + (showNow ? ' is-pop' : '');
    Object.assign(img.style, { left: p.l + '%', top: p.t + '%', width: p.w + '%', height: p.h + '%' });
    expPillLayer.append(img);
    return { el: img, y: p.y, popped: showNow };
  });
}
let expRun = 0;
async function playExp(key = 'jackpot', quick = false) {
  const id = ++expRun;
  const set = EXP_SETS[key] || EXP_SETS.jackpot;
  expBookImg.src = set.clean;
  expOvImg.src = set.ov; expOvImg.height = set.ovH; expOvImg.alt = set.ovAlt;
  $$('[data-exp]').forEach(b => {
    const on = b.dataset.exp === key;
    b.classList.toggle('is-on', on); b.setAttribute('aria-selected', on);
  });
  expKeys.forEach(k => k.classList.remove('down'));
  if (!moving) { mountPills(set, true); expDemo.dataset.phase = 'ready'; expCur.style.opacity = 0; return; }

  const pills = mountPills(set, false);
  expDemo.dataset.phase = 'idle';
  expScan.style.transform = 'translate3d(0,0,0)';
  if (!quick) {
    const stageR = $('.exp-stage', expDemo).getBoundingClientRect();
    const bookR = expBookWrap.getBoundingClientRect();
    const tx = (bookR.left - stageR.left) + bookR.width * 0.56;
    const ty = (bookR.top - stageR.top) + bookR.height * 0.44;
    expCur.style.opacity = 0;
    expCur.style.transform = `translate3d(${(tx - 68).toFixed(1)}px,${(ty + 96).toFixed(1)}px,0)`;
    await wait(140); if (id !== expRun) return;
    expCur.style.opacity = 1;
    expCur.style.transform = `translate3d(${tx.toFixed(1)}px,${ty.toFixed(1)}px,0)`;
    await wait(520); if (id !== expRun) return;
    expDemo.dataset.phase = 'key';
    expKeys[0].classList.add('down'); await wait(100); if (id !== expRun) return;
    expKeys[1].classList.add('down'); await wait(160); if (id !== expRun) return;
    expKeys.forEach(k => k.classList.remove('down'));
  } else {
    expCur.style.opacity = 0;
    await wait(60); if (id !== expRun) return;
  }
  expDemo.dataset.phase = 'scan';

  // Плавный и быстрый 60fps скан книги (~620мс) — при клике по табу срабатывает без задержки
  const h = expBookWrap.clientHeight || 500;
  const t0 = performance.now(), dur = 620;
  await new Promise(resolve => {
    const step = now => {
      if (id !== expRun) return resolve();
      const p = clamp((now - t0) / dur, 0, 1);
      const eased = p < 0.5 ? 2 * p * p : 1 - (-2 * p + 2) ** 2 / 2;
      const pct = eased * 100;
      expScan.style.transform = `translate3d(0,${((pct / 100) * (h + 84)).toFixed(1)}px,0)`;
      for (const item of pills) {
        if (!item.popped && pct >= item.y - 2) {
          item.popped = true;
          item.el.classList.add('is-pop', 'is-flash');
          setTimeout(() => item.el.classList.remove('is-flash'), 420);
        }
      }
      if (p < 1) requestAnimationFrame(step); else resolve();
    };
    requestAnimationFrame(step);
  });
  if (id !== expRun) return;
  for (const item of pills) if (!item.popped) item.el.classList.add('is-pop');
  expDemo.dataset.phase = 'ready';
  expCur.style.opacity = 0;
}
mountPills(EXP_SETS.jackpot, true);
$$('[data-exp]').forEach(b => b.addEventListener('click', () => playExp(b.dataset.exp, true)));
$('[data-exp-replay]').addEventListener('click', () => {
  playExp($('[data-exp].is-on')?.dataset.exp || 'jackpot', false);
});
seen(expDemo, () => playExp('jackpot'), 0.35);

// ---------- Океан («Неизведанные воды»): живая разведка Атласа из Море1.mov ----------
const seaWrap = $('.sea-wrap'), seaFrame = $('.sea-frame'), seaCur = $('.sea-cur'), seaBadge = $('.sea-badge span');
const seaCompare = $('.sea-compare'), seaRange = $('input', seaCompare);
const seaPills = $$('[data-sea-step]');
const SHIP_X = 0.4125, SHIP_Y = 0.6322;
const SEA_TEXT = [
  'Шаг 1 · Наводим на кораблик — видны только «Слухи об острове»',
  'Шаг 2 · Alt+E — оверлей раскрыл босса Ворану (~37 div) и метку «Опыт не теряется»',
  'Шаг 3 · Тратим журнал и открываем область кликом',
  'Шаг 4 · Туман развеян — потяни ползунок «До / После»'
];
let seaRun = 0;
function placeSeaCur(nx, ny, show = true) {
  const r = seaFrame.getBoundingClientRect();
  const pos = `translate3d(${(r.width * nx).toFixed(1)}px,${(r.height * ny).toFixed(1)}px,0)`;
  seaCur.style.setProperty('--cur-pos', pos);
  seaCur.style.transform = pos;
  seaCur.style.opacity = show ? 1 : 0;
}
function setSeaStep(step, fromUser = false) {
  seaWrap.dataset.step = String(step);
  if (step === 0 && fromUser) seaWrap.dataset.tt = 'on';
  if (step >= 1) seaWrap.dataset.tt = 'on';
  seaPills.forEach(p => p.classList.toggle('is-on', +p.dataset.seaStep === step));
  seaBadge.textContent = SEA_TEXT[step] || '';
  if (step === 3) {
    seaWrap.style.setProperty('--wipe', '50%');
    seaRange.value = '50';
    seaCompare.hidden = false;
  } else {
    seaCompare.hidden = true;
    seaWrap.style.removeProperty('--wipe');
  }
  seaCur.classList.remove('is-click');
  if (step === 0 && fromUser) placeSeaCur(SHIP_X, SHIP_Y, true);
  else if (step === 1 || step === 2) placeSeaCur(SHIP_X, SHIP_Y, true);
  else if (fromUser) seaCur.style.opacity = 0;
}
async function playSea() {
  const id = ++seaRun;
  if (!moving) { setSeaStep(1, true); return; }
  delete seaWrap.dataset.tt;
  setSeaStep(0);
  placeSeaCur(0.28, 0.80, false);
  await wait(320); if (id !== seaRun) return;
  // Курсор плавно подлетает к кораблику -> всплывает игровая карточка «Слухи об острове»
  placeSeaCur(SHIP_X, SHIP_Y, true);
  await wait(580); if (id !== seaRun) return;
  seaWrap.dataset.tt = 'on';
  await wait(1150); if (id !== seaRun) return;
  // Нажимаем Alt+E -> справа от слухов выезжает живой оверлей WraeScope!
  setSeaStep(1);
  await wait(3600); if (id !== seaRun) return;
  // Кликаем по кораблику -> синие молнии развеивают туман (даём 1.85с рассмотреть вспышку и маршруты!)
  seaCur.classList.add('is-click');
  await wait(150); if (id !== seaRun) return;
  seaCur.classList.remove('is-click');
  setSeaStep(2);
  await wait(1850); if (id !== seaRun) return;
  // Область открыта -> ставим разделитель «До / После» на 38%, чтобы сразу было наглядно сравнение!
  seaWrap.dataset.step = '3';
  seaPills.forEach(p => p.classList.toggle('is-on', +p.dataset.seaStep === 3));
  seaBadge.textContent = SEA_TEXT[3];
  seaWrap.style.setProperty('--wipe', '38%');
  seaRange.value = '38';
  seaCompare.hidden = false;
  seaCur.style.opacity = 0;
}
seaPills.forEach(p => p.addEventListener('click', () => {
  seaRun++;
  setSeaStep(+p.dataset.seaStep, true);
}));
$('[data-sea-replay]').addEventListener('click', playSea);
seaRange.addEventListener('input', () => {
  seaWrap.dataset.dragging = '';
  seaWrap.style.setProperty('--wipe', seaRange.value + '%');
});
seaRange.addEventListener('pointerup', () => delete seaWrap.dataset.dragging);
seaRange.addEventListener('pointercancel', () => delete seaWrap.dataset.dragging);
seen(seaFrame, () => playSea(), 0.35);

// ---------- Ритуал («Дары»): вертикальный луч по сетке + вспышка каждой ячейки + подсветка топ-награды ----------
const ritDemo = $('.rit-demo');
const ritImg = $('.rit-img', ritDemo), ritOvImg = $('.rit-ov-img', ritDemo);
const ritPanel = $('.rit-panel', ritDemo), ritPillLayer = $('.rit-pills', ritDemo);
const ritScan = $('.rit-scan', ritDemo), ritCur = $('.demo-cur', ritDemo);
const ritJackpot = $('.rit-jackpot', ritDemo);
const ritKeys = $$('.demo-keys kbd', ritDemo);
const RIT_SETS = {
  omen: {
    clean: 'img/demo/rit-omen-clean.webp', ov: 'img/demo/rit-omen-ov.webp', ovH: 296,
    bookAlt: 'Окно «Дары» ритуала со свечами, оменами и уникальными наградами',
    ovAlt: 'Окно WraeScope: Награды ритуала — A1 Предзнаменование кристаллизации правши 158 ex',
    topCell: { l: 9.155, t: 23.416, w: 6.808, h: 6.561 },
    scanL: '7.5%', scanW: '17%',
    topIdx: 0,
    pills: [
      { src: 'img/demo/rit-pill-omen-0.webp', l: 9.977,  t: 26.81,  w: 5.869, h: 3.054 },
      { src: 'img/demo/rit-pill-omen-1.webp', l: 16.549, t: 39.48,  w: 5.869, h: 2.828 },
      { src: 'img/demo/rit-pill-omen-2.webp', l: 10.798, t: 45.475, w: 5.047, h: 3.054 },
      { src: 'img/demo/rit-pill-omen-3.webp', l: 16.784, t: 57.919, w: 5.634, h: 3.054 },
      { src: 'img/demo/rit-pill-omen-4.webp', l: 11.502, t: 64.14,  w: 4.343, h: 2.941 },
      { src: 'img/demo/rit-pill-omen-5.webp', l: 10.798, t: 70.249, w: 4.577, h: 2.941 },
      { src: 'img/demo/rit-pill-omen-6.webp', l: 10.329, t: 76.471, w: 5.047, h: 2.828 },
      { src: 'img/demo/rit-pill-omen-7.webp', l: 18.545, t: 83.032, w: 3.873, h: 2.715 }
    ]
  },
  uniq: {
    clean: 'img/demo/rit-uniq-clean.webp', ov: 'img/demo/rit-uniq-ov.webp', ovH: 280,
    bookAlt: 'Окно «Дары» ритуала с уникальными предметами и поясами',
    ovAlt: 'Окно WraeScope: Награды ритуала — A9 Полуночная тесьма 14,8 ex и диапазоны цен уников',
    topCell: { l: 9.155, t: 73.077, w: 13.38, h: 6.561 },
    scanL: '7.5%', scanW: '30%',
    topIdx: 6,
    pills: [
      { src: 'img/demo/rit-pill-uniq-0.webp', l: 28.286, t: 39.48,  w: 6.925, h: 2.828 },
      { src: 'img/demo/rit-pill-uniq-1.webp', l: 16.667, t: 45.475, w: 5.751, h: 3.054 },
      { src: 'img/demo/rit-pill-uniq-2.webp', l: 23.944, t: 45.475, w: 4.343, h: 2.828 },
      { src: 'img/demo/rit-pill-uniq-3.webp', l: 15.728, t: 57.919, w: 6.69,  h: 3.054 },
      { src: 'img/demo/rit-pill-uniq-4.webp', l: 14.085, t: 64.14,  w: 8.333, h: 2.941 },
      { src: 'img/demo/rit-pill-uniq-5.webp', l: 16.667, t: 70.362, w: 5.751, h: 2.941 },
      { src: 'img/demo/rit-pill-uniq-6.webp', l: 17.254, t: 76.471, w: 5.164, h: 3.054 },
      { src: 'img/demo/rit-pill-uniq-7.webp', l: 18.545, t: 83.032, w: 3.873, h: 2.715 }
    ]
  }
};
function spawnRitBurst(p) {
  const b = document.createElement('i');
  b.className = 'rit-burst';
  Object.assign(b.style, { left: p.l + '%', top: p.t + '%', width: p.w + '%', height: p.h + '%' });
  ritPillLayer.append(b);
  setTimeout(() => b.remove(), 580);
}
function mountRitPills(set, showNow = false) {
  ritPillLayer.innerHTML = '';
  ritScan.style.setProperty('--scan-l', set.scanL || '7.5%');
  ritScan.style.setProperty('--scan-w', set.scanW || '30%');
  const tc = set.topCell;
  Object.assign(ritJackpot.style, { left: tc.l + '%', top: tc.t + '%', width: tc.w + '%', height: tc.h + '%' });
  return set.pills.map((p, idx) => {
    const img = document.createElement('img');
    img.src = p.src; img.alt = '';
    img.className = 'rit-pill' + (showNow ? ' is-pop' : '') + (idx === set.topIdx ? ' is-top' : '');
    Object.assign(img.style, { left: p.l + '%', top: p.t + '%', width: p.w + '%', height: p.h + '%' });
    ritPillLayer.append(img);
    return { el: img, data: p, y: p.t + p.h * 0.5, popped: showNow };
  });
}
let ritRun = 0;
async function playRit(key = 'omen', quick = false) {
  const id = ++ritRun;
  const set = RIT_SETS[key] || RIT_SETS.omen;
  ritImg.src = set.clean; ritImg.alt = set.bookAlt;
  ritOvImg.src = set.ov; ritOvImg.height = set.ovH; ritOvImg.alt = set.ovAlt;
  $$('[data-rit]').forEach(b => {
    const on = b.dataset.rit === key;
    b.classList.toggle('is-on', on); b.setAttribute('aria-selected', on);
  });
  ritKeys.forEach(k => k.classList.remove('down'));
  if (!moving) { mountRitPills(set, true); ritDemo.dataset.phase = 'ready'; ritCur.style.opacity = 0; return; }

  const pills = mountRitPills(set, false);
  ritDemo.dataset.phase = 'idle';
  ritScan.style.transform = 'translate3d(0,0,0)';
  if (!quick) {
    const stageR = $('.rit-stage', ritDemo).getBoundingClientRect();
    const panelR = ritPanel.getBoundingClientRect();
    const tx = (panelR.left - stageR.left) + panelR.width * 0.24;
    const ty = (panelR.top - stageR.top) + panelR.height * 0.44;
    ritCur.style.opacity = 0;
    ritCur.style.transform = `translate3d(${(tx + 96).toFixed(1)}px,${(ty + 90).toFixed(1)}px,0)`;
    await wait(120); if (id !== ritRun) return;
    ritCur.style.opacity = 1;
    ritCur.style.transform = `translate3d(${tx.toFixed(1)}px,${ty.toFixed(1)}px,0)`;
    await wait(520); if (id !== ritRun) return;
    ritDemo.dataset.phase = 'key';
    ritKeys[0].classList.add('down'); await wait(100); if (id !== ritRun) return;
    ritKeys[1].classList.add('down'); await wait(160); if (id !== ritRun) return;
    ritKeys.forEach(k => k.classList.remove('down'));
  } else {
    ritCur.style.opacity = 0;
    await wait(45); if (id !== ritRun) return;
  }
  ritDemo.dataset.phase = 'scan';

  // Вертикальный 60fps скан точно по столбцам наград — плашки и вспышки привязаны к реальной высоте ячейки
  const h = ritPanel.clientHeight || 560;
  const startY = h * 0.16, endY = h * 0.90;
  const t0 = performance.now(), dur = quick ? 620 : 860;
  await new Promise(resolve => {
    const step = now => {
      if (id !== ritRun) return resolve();
      const p = clamp((now - t0) / dur, 0, 1);
      const eased = p < 0.5 ? 2 * p * p : 1 - (-2 * p + 2) ** 2 / 2;
      const beamY = startY + (endY - startY) * eased;
      const beamPct = (beamY / h) * 100;
      ritScan.style.transform = `translate3d(0,${(beamY - 2).toFixed(1)}px,0)`;
      for (const item of pills) {
        if (!item.popped && beamPct >= item.y - 1.5) {
          item.popped = true;
          item.el.classList.add('is-pop', 'is-flash');
          spawnRitBurst(item.data);
          setTimeout(() => item.el.classList.remove('is-flash'), 420);
        }
      }
      if (p < 1) requestAnimationFrame(step); else resolve();
    };
    requestAnimationFrame(step);
  });
  if (id !== ritRun) return;
  for (const item of pills) if (!item.popped) item.el.classList.add('is-pop');
  ritDemo.dataset.phase = 'ready';
  ritCur.style.opacity = 0;
}
mountRitPills(RIT_SETS.omen, true);
$$('[data-rit]').forEach(b => b.addEventListener('click', () => playRit(b.dataset.rit, true)));
$('[data-rit-replay]').addEventListener('click', () => {
  playRit($('[data-rit].is-on')?.dataset.rit || 'omen', false);
});
seen(ritDemo, () => playRit('omen', false), 0.35);

// ---------- Автоопределение неопознанных уников («Алмаз» -> «Сердце Колодца» по иконке) ----------
const uidStage = $('.uid-stage'), uidBag = $('.uid-bag', uidStage), uidCards = $('.uid-cards', uidStage);
const uidCur = $('.uid-cur', uidStage), uidCardCur = $('.uid-card-cur', uidStage);
const uidKeys = $$('.uid-keys kbd', uidStage), uidPills = $$('[data-uid-step]');
let uidRun = 0;
function placeUidCur(nx, ny, show = true) {
  uidCur.style.left = (nx * 100).toFixed(2) + '%';
  uidCur.style.top = (ny * 100).toFixed(2) + '%';
  uidCur.style.opacity = show ? 1 : 0;
}
function placeUidCardCur(nx, ny, show = true) {
  const r = uidCards.getBoundingClientRect();
  const pos = `translate3d(${(r.width * nx).toFixed(1)}px,${(r.height * ny).toFixed(1)}px,0)`;
  uidCardCur.style.setProperty('--cc-pos', pos);
  uidCardCur.style.transform = pos;
  uidCardCur.style.opacity = show ? 1 : 0;
}
function setUidStep(step, fromUser = false) {
  uidStage.dataset.step = String(step);
  delete uidStage.dataset.scan;
  delete uidStage.dataset.keys;
  delete uidStage.dataset.spotGlow;
  uidKeys.forEach(k => k.classList.remove('down'));
  uidPills.forEach(p => p.classList.toggle('is-on', +p.dataset.uidStep === step));
  if (fromUser) {
    uidCardCur.style.opacity = 0;
    if (step === 0 || step === 1) placeUidCur(0.499, 0.653, true);
    else uidCur.style.opacity = 0;
  }
}
async function playUid() {
  const id = ++uidRun;
  if (!moving) { setUidStep(1, true); return; }
  setUidStep(0);
  uidCardCur.style.opacity = 0;
  placeUidCur(0.68, 0.84, false);
  await wait(240); if (id !== uidRun) return;
  // 1. Наводим курсор ровно на центральную ячейку неопознанного Алмаза (x=49.9%, y=65.3%)
  placeUidCur(0.499, 0.653, true);
  await wait(850); if (id !== uidRun) return;
  // 2. Нажимаем Alt + E -> короткий импульс сканера иконки -> мгновенная карточка «Сердце Колодца · По иконке»
  uidStage.dataset.keys = 'on';
  uidKeys[0].classList.add('down'); await wait(100); if (id !== uidRun) return;
  uidKeys[1].classList.add('down'); uidStage.dataset.scan = 'on';
  await wait(440); if (id !== uidRun) return;
  uidKeys.forEach(k => k.classList.remove('down'));
  delete uidStage.dataset.keys;
  delete uidStage.dataset.scan;
  setUidStep(1);
  await wait(3100); if (id !== uidRun) return;
  // 3. Показываем кнопку «Не тот? Выбрать (8)» в действии -> открывается сетка всех 8 уников на базе Алмаз
  uidCur.style.opacity = 0;
  placeUidCardCur(0.62, 0.36, false);
  await wait(120); if (id !== uidRun) return;
  placeUidCardCur(0.865, 0.132, true);
  uidStage.dataset.spotGlow = 'on';
  await wait(680); if (id !== uidRun) return;
  uidCardCur.classList.add('is-click');
  await wait(140); if (id !== uidRun) return;
  uidCardCur.classList.remove('is-click');
  delete uidStage.dataset.spotGlow;
  setUidStep(2);
  await wait(450); if (id !== uidRun) return;
  uidCardCur.style.opacity = 0;
  await wait(2900); if (id !== uidRun) return;
  // Возвращаемся на основной результат «По иконке» (1,73 div), чтобы карточка цены оставалась главной
  setUidStep(1, true);
}
uidPills.forEach(p => p.addEventListener('click', () => {
  uidRun++;
  setUidStep(+p.dataset.uidStep, true);
}));
$('[data-uid-pick]').addEventListener('click', () => { uidRun++; setUidStep(2, true); });
$('[data-uid-back]').addEventListener('click', () => { uidRun++; setUidStep(1, true); });
$('[data-uid-replay]').addEventListener('click', playUid);
seen(uidStage, () => playUid(), 0.35);

// ---------- Лот: раскрывается, подсветка по пунктам ----------
const lot = $('.lot'), SPOTS = { uvs: [322, 501, 412, 42], tier: [18, 672, 780, 226], rune: [18, 545, 880, 72], req: [245, 236, 566, 72] };
const spot = document.createElement('i'); spot.className = 'spot'; lot.append(spot);
const items = $$('[data-spot]'); let turn = 0;
function mark(el) {
  const [x, y, w, h] = SPOTS[el.dataset.spot];
  Object.assign(spot.style, { left: x / 10.56 + '%', top: y / 9.68 + '%', width: w / 10.56 + '%', height: h / 9.68 + '%' });
  spot.classList.add('on'); items.forEach(i => i.classList.toggle('on', i === el));
}
items.forEach(i => ['pointerenter', 'click'].forEach(e => i.addEventListener(e, () => { turn++; mark(i); })));
if (moving) lot.classList.add('shut');
seen(lot, async () => {
  await wait(moving ? 350 : 0); lot.classList.remove('shut'); await wait(moving ? 1200 : 0);
  const id = turn;
  for (const i of moving ? items : [items[0]]) { if (id !== turn) return; mark(i); await wait(2400); }
  if (id === turn) mark(items[0]);
}, 0.35);

// ---------- Режимы поиска ----------
const LOW = 460, HIGH = 620, LOTS = [466, 472, 479, 484, 491, 496, 502, 507, 511, 518, 522, 527, 531, 538, 540, 546, 551, 556, 563, 571, 578, 589, 601, 612];
const track = $('.track'), from = $('#from'), radios = $$('.modes input'), pos = v => (v - LOW) / (HIGH - LOW) * 100 + '%';
$('.scale').hidden = false; $('.mine').style.left = pos(542.5);
const dots = LOTS.map((v, i) => { const d = document.createElement('i'); d.className = 'lotdot'; d.style.left = pos(v); d.style.setProperty('--r', [0, 1.6, 0.7, 2.2][i % 4]); track.append(d); return d; });
let shown = 515, count = 0;
function mode(v) {
  track.style.setProperty('--k', (HIGH - v) / (HIGH - LOW));
  const start = shown, t0 = performance.now(), id = ++count;
  const step = now => {
    const p = moving ? Math.min(1, Math.max(0, now - t0) / 700) : 1, e = 1 - (1 - p) ** 3;
    shown = start + (v - start) * e;
    from.textContent = p < 1 ? Math.round(shown) : String(v).replace('.', ',');
    dots.forEach((d, i) => d.classList.toggle('hit', LOTS[i] >= shown));
    if (p < 1 && id === count) requestAnimationFrame(step);
  };
  step(t0);
  $('#count').textContent = `Подходит лотов: ${LOTS.filter(x => x >= v).length} из ${LOTS.length}.`;
}
let touched = false;
radios.forEach(r => r.addEventListener('change', () => { touched = true; mode(+r.value); }));
mode(515);
seen($('.modes fieldset'), async () => {
  if (!moving) return;
  for (const i of [0, 2, 1]) { await wait(i ? 1900 : 700); if (touched) return; radios[i].checked = true; mode(+radios[i].value); }
}, 1);

// ---------- Остановка / включение анимации ----------
const still = $('.still');
function motion(on) {
  moving = on; document.documentElement.classList.toggle('calm', !on);
  still.textContent = on ? 'Остановить анимацию' : 'Включить анимацию';
  if (on) { wake(0.5); show(); }
  else {
    run++; expRun++; seaRun++; ritRun++; uidRun++; calm(); lot.classList.remove('shut');
    expDemo.dataset.phase = 'ready'; expCur.style.opacity = 0;
    ritDemo.dataset.phase = 'ready'; ritCur.style.opacity = 0;
    setSeaStep(1, true);
    setUidStep(1, true);
    scenes.forEach(s => s.draw(0));
    updateTextures(0);
  }
}
still.hidden = false; still.addEventListener('click', () => motion(!moving));
reduce.addEventListener('change', () => motion(!reduce.matches));
motion(moving);

// Номер последней стабильной версии; если GitHub не ответит, строка просто останется без него
fetch('https://api.github.com/repos/pavelmzs/WraeScope/releases/latest').then(r => r.ok ? r.json() : null).then(r => {
  if (r && /^v[\d.]+$/.test(r.tag_name)) $('#ver').textContent = ', версия ' + r.tag_name.slice(1);
}).catch(() => {});
}
