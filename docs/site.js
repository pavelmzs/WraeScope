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
const MOTE_TEAL = sprite(32, [[0, 'rgba(220,255,244,1)'], [.32, 'rgba(130,224,200,.52)'], [1, 'rgba(60,150,130,0)']]);
const MOTE_SEA = sprite(32, [[0, 'rgba(226,246,255,1)'], [.35, 'rgba(132,196,216,.48)'], [1, 'rgba(42,96,122,0)']]);
const MOTE_EMBER = sprite(32, [[0, 'rgba(255,222,150,1)'], [.3, 'rgba(255,124,48,.62)'], [1, 'rgba(170,30,12,0)']]);
const GLOW = sprite(128, [[0, 'rgba(255,188,92,.65)'], [.3, 'rgba(232,126,44,.22)'], [1, 'rgba(180,76,22,0)']]);
const GLOW_RED = sprite(128, [[0, 'rgba(205,58,36,.52)'], [.35, 'rgba(130,22,18,.22)'], [1, 'rgba(60,8,8,0)']]);
const GLOW_SEA = sprite(128, [[0, 'rgba(120,206,232,.56)'], [.36, 'rgba(54,124,158,.24)'], [1, 'rgba(12,38,54,0)']]);
const GLOW_JADE = sprite(128, [[0, 'rgba(148,228,198,.46)'], [.38, 'rgba(68,142,122,.18)'], [1, 'rgba(16,44,40,0)']]);
const MIST = sprite(160, [[0, 'rgba(142,188,200,.24)'], [.42, 'rgba(84,126,140,.12)'], [1, 'rgba(24,48,58,0)']]);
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

// Плавный скролл-параллакс для всех полноширинных панорамных фонов (#expedition, #ocean, #ritual, #unid, #lots)
const texPlates = $$('.bg-plate').map(el => ({
  el, host: el.parentElement, cur: 0
}));
const plateMap = new Map(texPlates.map(p => [p.host, p]));
function updateTextures(dt) {
  const ease = dt > 0 ? 1 - Math.exp(-dt * 7) : 1;
  const vh = innerHeight || 800;
  for (const p of texPlates) {
    const r = p.host.getBoundingClientRect();
    if (r.bottom < -160 || r.top > vh + 160) continue;
    const progress = clamp((vh / 2 - (r.top + r.height / 2)) / ((vh + r.height) / 2), -1, 1);
    const target = moving ? progress * 38 : 0;
    p.cur += (target - p.cur) * ease;
    p.el.style.transform = `translate3d(0,${p.cur.toFixed(2)}px,0) scale(1.07)`;
  }
}

// ---------- Лёгкие живые эффекты поверх панорамных фонов ----------
const AMB_CFG = {
  expedition: { iw: 1344, ih: 756, sprite: MOTE, count: 38 },
  ocean:      { iw: 1277, ih: 725, sprite: MOTE_SEA, count: 40 },
  ritual:     { iw: 1215, ih: 697, sprite: MOTE_EMBER, count: 44, candles: [
    [0.028, 0.581, 0.90], [0.067, 0.515, 0.72], [0.119, 0.552, 0.68],
    [0.934, 0.485, 1.05], [0.984, 0.565, 0.85]
  ]},
  unid:       { iw: 1291, ih: 731, sprite: MOTE_TEAL, count: 46 },
  lots:       { iw: 1344, ih: 756, sprite: MOTE, count: 24, glow: [0.997, 0.481] }
};

class AmbientScene {
  constructor(cv) {
    this.cv = cv;
    this.kind = cv.dataset.amb;
    this.cfg = AMB_CFG[this.kind];
    this.host = cv.parentElement;
    this.plate = plateMap.get(this.host);
    this.g = cv.getContext('2d');
    this.t = Math.random() * 50;
    this.visible = false;
    this.flash = 0;
    this.nextFlash = rnd(4.5, 9.0);
    this.flashEcho = 0;
    this.size();
    new ResizeObserver(() => { this.size(); this.draw(0); }).observe(this.host);
    new IntersectionObserver(e => { this.visible = e.at(-1).isIntersecting; wake(); }, { rootMargin: '120px' }).observe(this.host);
  }
  size() {
    const r = this.cv.getBoundingClientRect();
    this.w = Math.max(1, r.width); this.h = Math.max(1, r.height);
    const d = Math.min(devicePixelRatio || 1, 1.5) * quality;
    this.d = d;
    this.cv.width = Math.round(this.w * d);
    this.cv.height = Math.round(this.h * d);
    const n = Math.max(12, Math.round(this.cfg.count * quality * clamp(this.w / 1440, 0.65, 1.15)));
    this.motes = Array.from({ length: n }, () => this.makeMote({}, true));
    if (this.kind === 'ocean') {
      this.fogBanks = Array.from({ length: 6 }, (_, i) => ({
        x: i * (this.w / 3.8) - this.w * 0.1,
        y: rnd(0.28, 0.84),
        rw: rnd(0.26, 0.44),
        rh: rnd(0.13, 0.22),
        spd: rnd(16, 30) * (i % 2 ? 1 : -0.8),
        a: rnd(0.46, 0.72),
        p: rnd(0, 7)
      }));
      this.glints = Array.from({ length: 18 }, () => ({
        u: rnd(0.03, 0.97), v: rnd(0.68, 0.95),
        w: rnd(30, 86), p: rnd(0, 7), s: rnd(1.0, 2.2)
      }));
    }
  }
  makeMote(m, anywhere = false) {
    const k = this.kind;
    if (k === 'ritual') {
      // Угли чаще поднимаются с флангов (у корней и свечей) и от рунного круга внизу
      const band = Math.random();
      const x = band < 0.34 ? rnd(0.0, 0.24) * this.w : band < 0.68 ? rnd(0.76, 1.0) * this.w : rnd(0.22, 0.78) * this.w;
      return Object.assign(m, {
        x, y: anywhere ? rnd(0, this.h) : this.h + rnd(4, 24),
        r: rnd(1.8, 4.4), vx: rnd(-9, 9), vy: -rnd(14, 34),
        p: rnd(0, 7), s: rnd(0.9, 2.2), alt: Math.random() < 0.3
      });
    }
    if (k === 'unid') {
      // Кристальные частицы в левом и правом нефритовых лучах
      const left = Math.random() < 0.5;
      const x = left ? rnd(0.02, 0.40) * this.w : rnd(0.60, 0.98) * this.w;
      return Object.assign(m, {
        x, y: anywhere ? rnd(0.12, 0.92) * this.h : rnd(0.16, 0.58) * this.h,
        r: rnd(1.5, 3.8), vx: (left ? 1 : -1) * rnd(7, 16), vy: rnd(3, 11),
        p: rnd(0, 7), s: rnd(0.7, 1.8), alt: Math.random() < 0.28
      });
    }
    if (k === 'ocean') {
      return Object.assign(m, {
        x: anywhere ? rnd(0, this.w) : -14,
        y: rnd(0.18, 0.94) * this.h,
        r: rnd(1.6, 4.0), vx: rnd(12, 28), vy: -rnd(2, 9),
        p: rnd(0, 7), s: rnd(0.6, 1.5), alt: Math.random() < 0.18
      });
    }
    if (k === 'lots') {
      return Object.assign(m, {
        x: anywhere ? rnd(0.42, 1.0) * this.w : this.w + rnd(0, 14),
        y: anywhere ? rnd(0.12, 0.88) * this.h : rnd(0.28, 0.72) * this.h,
        r: rnd(1.6, 3.6), vx: -rnd(8, 20), vy: -rnd(6, 16),
        p: rnd(0, 7), s: rnd(0.6, 1.4), alt: false
      });
    }
    // expedition
    return Object.assign(m, {
      x: anywhere ? rnd(0, this.w) : rnd(0.04, 0.96) * this.w,
      y: anywhere ? rnd(0, this.h) : this.h + rnd(4, 22),
      r: rnd(1.6, 4.2), vx: rnd(-8, 8), vy: -rnd(9, 24),
      p: rnd(0, 7), s: rnd(0.6, 1.6), alt: Math.random() < 0.25
    });
  }
  plateBox() {
    const oyH = this.h * 0.12;
    const py = this.plate ? this.plate.cur : 0;
    return coverRect(this.w, this.h + oyH * 2, this.cfg.iw, this.cfg.ih, 0.5, 0.5, 0, py - oyH, 1.07);
  }
  draw(dt) {
    const { g, w, h, d, kind } = this;
    this.t += dt;
    const t = this.t;
    const box = this.plateBox();
    const px = u => box.x + box.w * u;
    const py = v => box.y + box.h * v;

    g.setTransform(d, 0, 0, d, 0, 0);
    g.clearRect(0, 0, w, h);
    g.save();
    g.globalCompositeOperation = 'lighter';

    if (kind === 'expedition') {
      const cx = px(0.50), cy = py(0.50);
      // 1. Мягкое дыхание багрового сердца позади книги
      const bR = Math.max(w, h) * 0.44;
      g.globalAlpha = 0.20 + 0.06 * Math.sin(t * 0.65);
      g.drawImage(GLOW_RED, cx - bR, cy - bR, bR * 2, bR * 2);

      // 2. Очень деликатные вращающиеся латунные дуги астролябии поверх нарисованного круга
      const r1 = box.h * 0.435, r2 = box.h * 0.345;
      g.strokeStyle = '#e8bd6a';
      g.lineWidth = 1.2;
      g.globalAlpha = 0.11 + 0.03 * Math.sin(t * 0.9);
      g.save(); g.translate(cx, cy); g.rotate(t * 0.022);
      for (let i = 0; i < 4; i++) {
        const a0 = i * (Math.PI / 2) + 0.12;
        g.beginPath(); g.arc(0, 0, r1, a0, a0 + 0.92); g.stroke();
      }
      g.lineWidth = 1;
      for (let i = 0; i < 24; i++) {
        const a = i * (Math.PI / 12);
        const len = i % 3 === 0 ? 12 : 6;
        g.beginPath();
        g.moveTo(Math.cos(a) * (r1 - len), Math.sin(a) * (r1 - len));
        g.lineTo(Math.cos(a) * r1, Math.sin(a) * r1);
        g.stroke();
      }
      g.restore();

      g.save(); g.translate(cx, cy); g.rotate(-t * 0.03);
      g.globalAlpha = 0.085 + 0.025 * Math.sin(t * 0.7 + 1.4);
      g.setLineDash([14, 18]);
      g.beginPath(); g.arc(0, 0, r2, 0, Math.PI * 2); g.stroke();
      g.setLineDash([]);
      g.restore();
    }

    if (kind === 'ocean') {
      // 1. Медленные полосы морского тумана над горизонтом и водой
      g.globalCompositeOperation = 'screen';
      for (const b of this.fogBanks) {
        b.x += b.spd * dt;
        const bw = b.rw * w, bh = b.rh * h;
        if (b.spd > 0 && b.x - bw > w + 40) b.x = -bw - 40;
        if (b.spd < 0 && b.x + bw < -40) b.x = w + bw + 40;
        const by = b.y * h + Math.sin(t * 0.25 + b.p) * 8;
        g.globalAlpha = b.a * (0.78 + 0.22 * Math.sin(t * 0.35 + b.p));
        g.drawImage(MIST, b.x - bw, by - bh, bw * 2, bh * 2);
      }
      g.globalCompositeOperation = 'lighter';

      // 2. Редкая глухая далёкая зарница за астролябией и туманом
      if (moving && dt > 0) {
        this.nextFlash -= dt;
        if (this.nextFlash <= 0) {
          this.flash = 0.95;
          this.flashEcho = 0.22;
          this.nextFlash = rnd(5.5, 10.0);
        }
        if (this.flashEcho > 0) {
          this.flashEcho -= dt;
          if (this.flashEcho <= 0) this.flash = Math.max(this.flash, 0.68);
        }
        this.flash = Math.max(0, this.flash - dt * 1.3);
      }
      const ax = px(0.50), ay = py(0.42);
      const aR = Math.max(w, h) * 0.44;
      g.globalAlpha = 0.22 + 0.06 * Math.sin(t * 0.58) + this.flash * 0.42;
      g.drawImage(GLOW_SEA, ax - aR, ay - aR, aR * 2, aR * 2);
      if (this.flash > 0.02) {
        const ringR = box.h * 0.41;
        g.strokeStyle = 'rgba(176,232,255,0.75)';
        g.lineWidth = 1.8;
        g.globalAlpha = this.flash * 0.30;
        g.beginPath(); g.arc(px(0.50), py(0.50), ringR, Math.PI * 1.06, Math.PI * 1.94); g.stroke();
      }

      // 3. Деликатные лунные блики на гребнях волн
      g.fillStyle = '#b4e4f5';
      for (const s of this.glints) {
        const gx = px(s.u) + Math.sin(t * 0.72 + s.p) * 18;
        const gy = py(s.v);
        const tw = Math.max(0, Math.sin(t * s.s + s.p));
        g.globalAlpha = tw * tw * (0.24 + this.flash * 0.20);
        g.fillRect(gx - s.w / 2, gy, s.w, 1.8);
      }
    }

    if (kind === 'ritual') {
      // 1. Тёплое дыхание корней по краям сцены
      const rEdge = Math.max(w, h) * 0.28;
      g.globalAlpha = 0.22 + 0.07 * Math.sin(t * 0.9);
      g.drawImage(GLOW_RED, px(0.05) - rEdge, py(0.54) - rEdge, rEdge * 2, rEdge * 2);
      g.globalAlpha = 0.20 + 0.07 * Math.sin(t * 0.85 + 2.1);
      g.drawImage(GLOW_RED, px(0.95) - rEdge, py(0.52) - rEdge, rEdge * 2, rEdge * 2);

      // 2. Живое мерцание свечей строго по реальным огонькам bg-ritual.webp
      const unit = Math.max(20, box.w * 0.042);
      this.cfg.candles.forEach(([u, v, k], i) => {
        const fx = px(u), fy = py(v);
        const flick = Math.sin(t * 8.2 + i * 2.4) * 0.45 + Math.sin(t * 14.3 + i * 3.9) * 0.27 + Math.sin(t * 3.3 + i) * 0.28;
        const halo = unit * k * (2.2 + flick * 0.28);
        g.globalAlpha = 0.56 + flick * 0.16;
        g.drawImage(GLOW, fx - halo, fy - halo, halo * 2, halo * 2);
        const core = unit * k * (0.34 + flick * 0.08);
        g.globalAlpha = 0.72 + flick * 0.2;
        g.drawImage(FLAME, fx - core, fy - core * 1.2, core * 2, core * 2);
      });

      // 3. Пульсирующий отсвет в вырезанном рунном круге на полу
      const rcx = px(0.50), rcy = py(0.77);
      const rx = box.w * 0.205, ry = box.h * 0.076;
      const pulse = 0.5 + 0.5 * Math.sin(t * 0.95);
      g.save();
      g.translate(rcx, rcy);
      g.scale(1, ry / rx);
      g.globalAlpha = 0.16 + pulse * 0.12;
      g.drawImage(GLOW_RED, -rx * 1.1, -rx * 1.1, rx * 2.2, rx * 2.2);
      g.strokeStyle = '#e89d58';
      g.lineWidth = 2.0;
      g.globalAlpha = 0.16 + pulse * 0.12;
      g.rotate(t * 0.045);
      g.setLineDash([18, 22]);
      g.beginPath(); g.arc(0, 0, rx * 0.92, 0, Math.PI * 2); g.stroke();
      g.setLineDash([]);
      g.restore();
    }

    if (kind === 'unid') {
      // 1. Два мягко дышащих диагональных луча нефритового света между колоннами
      const b1 = 0.16 + 0.06 * Math.sin(t * 0.58);
      const b2 = 0.14 + 0.05 * Math.sin(t * 0.52 + 1.9);
      const drawShaft = (x0, y0, x1, y1, spread, alpha) => {
        const lg = g.createLinearGradient(x0, y0, x1, y1);
        lg.addColorStop(0, `rgba(168,236,214,${alpha})`);
        lg.addColorStop(0.55, `rgba(98,176,158,${alpha * 0.5})`);
        lg.addColorStop(1, 'rgba(32,76,68,0)');
        g.fillStyle = lg;
        g.globalAlpha = 1;
        g.beginPath();
        g.moveTo(x0, y0 - spread * 0.45);
        g.lineTo(x1 + spread * 0.35, y1 - spread);
        g.lineTo(x1 - spread * 0.35, y1 + spread);
        g.lineTo(x0, y0 + spread * 0.55);
        g.closePath();
        g.fill();
      };
      drawShaft(px(0.06), py(0.26), px(0.42), py(0.74), box.h * 0.18, b1);
      drawShaft(px(0.94), py(0.24), px(0.58), py(0.74), box.h * 0.18, b2);

      // 2. Мягкий нефритовый отсвет на плитах пола
      const fR = box.w * 0.28;
      g.globalAlpha = 0.16 + 0.05 * Math.sin(t * 0.7 + 0.8);
      g.drawImage(GLOW_JADE, px(0.28) - fR, py(0.84) - fR * 0.4, fR * 2, fR * 0.8);
      g.drawImage(GLOW_JADE, px(0.72) - fR, py(0.84) - fR * 0.4, fR * 2, fR * 0.8);

      // 3. Едва заметный золотой перелив по позолоченным узорам колонн
      const shimmerY = (t * 0.14) % 1;
      const sy = py(0.22 + shimmerY * 0.56);
      const sg = Math.sin(shimmerY * Math.PI);
      const gr = box.w * 0.036;
      g.globalAlpha = sg * 0.28;
      g.drawImage(GLOW, px(0.055) - gr, sy - gr * 1.4, gr * 2, gr * 2.8);
      g.drawImage(GLOW, px(0.945) - gr, sy - gr * 1.4, gr * 2, gr * 2.8);
    }

    if (kind === 'lots') {
      const [u, v] = this.cfg.glow;
      const bR = Math.max(w, h) * 0.36;
      g.globalAlpha = 0.26 + 0.08 * Math.sin(t * 0.82) + 0.03 * Math.sin(t * 2.1);
      g.drawImage(GLOW, px(u) - bR, py(v) - bR, bR * 2, bR * 2);
    }

    // Скользящий отсвет по краю сцены. Используем уже загруженные спрайты.
    if (kind !== 'lots') {
      const light = kind === 'ocean' ? GLOW_SEA : kind === 'unid' ? GLOW_JADE : GLOW;
      const x = w * (0.5 + 0.36 * Math.sin(t * 0.28));
      const y = h * (0.91 + 0.055 * Math.cos(t * 0.53));
      const radius = Math.min(w * 0.36, h * 0.58);
      g.globalAlpha = 0.36 + 0.10 * Math.sin(t * 0.86);
      g.drawImage(light, x - radius, y - radius * 0.48, radius * 2, radius * 0.96);
      g.globalAlpha = 0.24;
      g.drawImage(light, w - x - radius, -radius * 0.5, radius * 2, radius * 1.2);
    }

    // 4. Общие парящие частицы-пылинки для каждой сцены
    for (const m of this.motes) {
      m.x += (m.vx + Math.sin(t * 0.55 + m.p) * 8) * dt;
      m.y += m.vy * dt;
      const out = m.y < -20 || m.y > h + 28 || m.x < -28 || m.x > w + 28;
      if (out) this.makeMote(m, false);
      const pulse = 0.35 + 0.65 * Math.sin(t * m.s + m.p);
      g.globalAlpha = pulse * (kind === 'unid' ? 0.72 : 0.62);
      const spr = m.alt ? MOTE : this.cfg.sprite;
      g.drawImage(spr, m.x - m.r, m.y - m.r, m.r * 2, m.r * 2);
    }

    g.restore();
  }
}

const ambScenes = $$('.amb-fx').map(cv => new AmbientScene(cv));

let frame = 0, last = 0, slow = 0, scrollKick = 0;
function tick(now) {
  frame = 0;
  const dt = Math.min(0.05, Math.max(0, (now - last) / 1000));
  last = now;
  const live = scenes.filter(s => s.visible);
  const liveAmb = ambScenes.filter(s => s.visible);
  updateTextures(dt);
  live.forEach(s => s.draw(dt));
  liveAmb.forEach(s => s.draw(dt));

  slow = Math.max(0, slow + (dt > 0.032 ? 1 : -1));
  if (slow > 45 && quality > 0.55) { quality *= 0.72; slow = 0; scenes.forEach(s => s.size()); ambScenes.forEach(s => s.size()); }

  if ((live.length || liveAmb.length || scrollKick > 0) && moving && !document.hidden) {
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
    reward: 'Совершенный расплав', price: '32,2 div',
    clean: 'img/demo/exp-jackpot-clean.webp', ov: 'img/demo/exp-jackpot-ov.webp', ovH: 260,
    ovAlt: 'Окно WraeScope: Награды экспедиции — Совершенный расплав 32,2 div, Триумф Серли 1 div, Сидерий Утреда 229 ex',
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
    reward: '2 × Сфера хаоса', price: '40,6 ex',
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
    reward: '6 × Деталь доспеха', price: '15,2 ex',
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
function showReward(demo, set) {
  const finding = $('.finding', demo.closest('section'));
  $('strong', finding).textContent = set.reward;
  $('.amount', finding).textContent = set.price;
}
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
  expBookImg.alt = 'Книга экспедиции с ценами наград. ' + set.reward + ' — ' + set.price;
  expOvImg.src = set.ov; expOvImg.height = set.ovH; expOvImg.alt = set.ovAlt;
  showReward(expDemo, set);
  $$('[data-exp]').forEach(b => {
    const on = b.dataset.exp === key;
    b.classList.toggle('is-on', on); b.setAttribute('aria-pressed', on);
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
seen(expDemo, () => !expRun && playExp('jackpot'), 0.35);

// ---------- Океан («Неизведанные воды»): живая разведка Атласа из Море1.mov ----------
const seaWrap = $('.sea-wrap'), seaFrame = $('.sea-frame'), seaCur = $('.sea-cur'), seaBadge = $('.sea-badge span');
const seaCompare = $('.sea-compare'), seaRange = $('input', seaCompare);
const seaPills = $$('[data-sea-step]');
const SHIP_X = 0.4125, SHIP_Y = 0.6322;
const SEA_TEXT = [
  '«Последняя из павших…»',
  'Скорбный утёс · Босс Ворана',
  'Журнал потрачен · Область открыта',
  'Потяни ползунок и сравни карты'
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
  seaPills.forEach(p => {
    const on = +p.dataset.seaStep === step;
    p.classList.toggle('is-on', on);
    p.setAttribute('aria-pressed', on);
  });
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
  setSeaStep(3);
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
// Под картой на телефоне есть место для одной карточки. Автопереход
// к сравнению убрал бы её и сдвинул следующие главы во время чтения.
const narrowSea = matchMedia('(max-width: 640px)');
setSeaStep(1);
seen(seaFrame, () => !seaRun && !narrowSea.matches && playSea(), 0.35);

// ---------- Ритуал («Дары»): плавное раскрытие цен вслед за лучом ----------
const ritDemo = $('.rit-demo');
const ritImg = $('.rit-img', ritDemo), ritOvImg = $('.rit-ov-img', ritDemo);
const ritPanel = $('.rit-panel', ritDemo), ritPillLayer = $('.rit-pills', ritDemo);
const ritScan = $('.rit-scan', ritDemo), ritCur = $('.demo-cur', ritDemo);
const ritJackpot = $('.rit-jackpot', ritDemo);
const ritKeys = $$('.demo-keys kbd', ritDemo);
const RIT_SETS = {
  omen: {
    reward: 'A1 · Предзнаменование', price: '158 ex',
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
    reward: 'A9 · Полуночная тесьма', price: '14,8 ex',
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
    return { el: img, y: p.t + p.h * 0.5, popped: showNow };
  });
}
let ritRun = 0;
async function playRit(key = 'omen', quick = false) {
  const id = ++ritRun;
  const set = RIT_SETS[key] || RIT_SETS.omen;
  ritImg.src = set.clean; ritImg.alt = set.bookAlt;
  ritOvImg.src = set.ov; ritOvImg.height = set.ovH; ritOvImg.alt = set.ovAlt;
  showReward(ritDemo, set);
  $$('[data-rit]').forEach(b => {
    const on = b.dataset.rit === key;
    b.classList.toggle('is-on', on); b.setAttribute('aria-pressed', on);
  });
  ritKeys.forEach(k => k.classList.remove('down'));
  if (!moving) { mountRitPills(set, true); ritDemo.dataset.phase = 'ready'; ritCur.style.opacity = 0; return; }

  const pills = mountRitPills(set, false);
  ritDemo.dataset.phase = 'idle';
  ritScan.style.opacity = 0;
  // Начинаем проход, когда все цены уже можно отрисовать одним кадром.
  await Promise.allSettled([ritImg.decode(), ...pills.map(item => item.el.decode())]);
  if (id !== ritRun) return;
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

  // Нижняя кромка луча и центр каждой цены в процентах высоты сетки.
  // Равномерная скорость сохраняет интервалы даже в плотной середине списка.
  const start = 22, end = 90;
  const duration = quick ? 900 : 1250;
  const t0 = performance.now();
  await new Promise(resolve => {
    const step = now => {
      if (id !== ritRun) return resolve();
      const progress = clamp((now - t0) / duration, 0, 1);
      const y = start + (end - start) * progress;
      ritScan.style.transform = `translateY(${y}%)`;
      ritScan.style.opacity = Math.min(1, progress * 12, (1 - progress) * 10);
      for (const item of pills) {
        if (!item.popped && y >= item.y) {
          item.popped = true;
          item.el.classList.add('is-pop');
        }
      }
      if (progress < 1) requestAnimationFrame(step); else resolve();
    };
    requestAnimationFrame(step);
  });
  if (id !== ritRun) return;
  ritDemo.dataset.phase = 'ready';
  ritCur.style.opacity = 0;
}
// Не показываем готовые цены на мгновение перед первым проходом.
if (moving) ritDemo.dataset.phase = 'idle';
$$('[data-rit]').forEach(b => b.addEventListener('click', () => playRit(b.dataset.rit, true)));
$('[data-rit-replay]').addEventListener('click', () => {
  playRit($('[data-rit].is-on')?.dataset.rit || 'omen', false);
});
seen(ritDemo, () => !ritRun && playRit('omen', false), 0.35);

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
  uidCardCur.classList.remove('is-click');
  uidStage.dataset.step = String(step);
  $('.uid-price').inert = step !== 1;
  $('.uid-picker').inert = step !== 2;
  delete uidStage.dataset.scan;
  delete uidStage.dataset.keys;
  delete uidStage.dataset.spotGlow;
  uidKeys.forEach(k => k.classList.remove('down'));
  uidPills.forEach(p => {
    const on = +p.dataset.uidStep === step;
    p.classList.toggle('is-on', on);
    p.setAttribute('aria-pressed', on);
  });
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
setUidStep(1);
seen(uidStage, () => !uidRun && playUid(), 0.35);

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
    run++; seaRun++; uidRun++; calm(); lot.classList.remove('shut');
    playExp($('[data-exp].is-on').dataset.exp);
    playRit($('[data-rit].is-on').dataset.rit);
    setSeaStep(1, true);
    setUidStep(1, true);
    scenes.forEach(s => s.draw(0));
    updateTextures(0);
    ambScenes.forEach(s => s.draw(0));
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
