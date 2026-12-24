// Живая сцена, показ программы и примеры на странице. Без скриптов сайт остаётся рабочим и полным.
{
const $ = (s, r = document) => r.querySelector(s), $$ = (s, r = document) => [...r.querySelectorAll(s)];
const reduce = matchMedia('(prefers-reduced-motion: reduce)');
const narrow = matchMedia('(max-width: 980px)');
let moving = !reduce.matches;
const wait = ms => new Promise(r => setTimeout(r, ms));
const seen = (el, fn, k) => new IntersectionObserver((e, o) => { if (e.at(-1).isIntersecting) { o.disconnect(); fn(); } }, { threshold: k }).observe(el);

// ---------- сцена: координаты рисунка 3600 на 2300 ----------
const W = 3600, CX = 2200, FLOOR = 1900;
const FIRE = [[2944, 1980], [2990, 1920], [3040, 2006], [3082, 1958], [970, 1960], [1010, 1912], [1054, 1982], [3390, 1950], [3430, 1910]];
const BANNERS = [[1455, 1], [2945, -1]];
const banner = new Image(); banner.src = 'img/banner.webp';

function sprite(size, stops) {
  const c = document.createElement('canvas'); c.width = c.height = size;
  const g = c.getContext('2d'), q = g.createRadialGradient(size / 2, size / 2, 0, size / 2, size / 2, size / 2);
  stops.forEach(([p, v]) => q.addColorStop(p, v)); g.fillStyle = q; g.fillRect(0, 0, size, size);
  return c;
}
const MOTE = sprite(32, [[0, 'rgba(255,232,170,1)'], [.3, 'rgba(255,205,120,.55)'], [1, 'rgba(255,160,60,0)']]);
const GLOW = sprite(128, [[0, 'rgba(255,186,90,.62)'], [.3, 'rgba(235,130,48,.2)'], [1, 'rgba(200,90,30,0)']]);
const rnd = (a, b) => a + Math.random() * (b - a);
let quality = 1;
const pointer = { x: 0, y: 0, px: -9999, py: -9999 };
addEventListener('pointermove', e => {
  if (e.pointerType !== 'mouse') return;
  pointer.x = e.clientX / innerWidth * 2 - 1; pointer.y = e.clientY / innerHeight * 2 - 1;
  pointer.px = e.clientX; pointer.py = e.clientY;
}, { passive: true });

class Scene {
  constructor(section) {
    this.section = section; this.hall = $('.hall', section); this.cv = $('.fx', section); this.g = this.cv.getContext('2d');
    this.mid = $('.mid', section); this.front = $('.front', section); this.follow = $$('.drop', section);
    this.sx = 0; this.sy = 0; this.t = Math.random() * 50; this.flash = 0; this.sparks = []; this.visible = false;
    this.rays = Array.from({ length: 11 }, (_, i) => ({ a: Math.PI / 2 + (i - 5) * .15 + rnd(-.04, .04), w: rnd(.02, .06), s: rnd(.15, .4), p: rnd(0, 7), o: rnd(.1, .24) }));
    this.size();
    new ResizeObserver(() => { this.size(); this.draw(0); }).observe(section);
    new IntersectionObserver(e => { this.visible = e.at(-1).isIntersecting; wake(); }, { rootMargin: '80px' }).observe(section);
  }
  size() {
    const a = this.cv.getBoundingClientRect(), b = this.hall.getBoundingClientRect();
    this.w = a.width; this.h = a.height; this.k = b.width / W; this.ox = b.left - a.left; this.oy = b.top - a.top;
    const d = Math.min(devicePixelRatio || 1, 1.5) * quality;
    this.cv.width = Math.round(this.w * d); this.cv.height = Math.round(this.h * d); this.d = d;
    const n = Math.round(Math.min(130, 45 + this.w * this.h / 14000) * quality);
    this.motes = Array.from({ length: n }, () => this.mote({}));
  }
  mote(m) {
    const l = -this.ox / this.k, r = l + this.w / this.k;
    return Object.assign(m, { x: rnd(l, r), y: rnd(150, 2150), r: rnd(3, 9) ** 1.25, vx: 0, vy: 0, up: rnd(8, 34), p: rnd(0, 7), z: rnd(.4, 1.5) });
  }
  burst() {
    this.flash = 1;
    for (let i = 0; i < 54; i++) {
      const s = i % 2 ? 1 : -1;
      this.sparks.push({ x: CX + s * rnd(300, 360), y: rnd(850, 1800), vx: s * rnd(60, 620), vy: rnd(-420, 60), r: rnd(6, 17), l: 1, f: rnd(.55, 1.2) });
    }
  }
  draw(dt) {
    const { g, k } = this; this.t += dt; const t = this.t;
    const e = 1 - Math.exp(-dt * 4);
    this.sx += (pointer.x + Math.sin(t * .23) * .35 - this.sx) * e;
    this.sy += (pointer.y - this.sy) * e;
    const near = Math.min(1, this.w / 1100), mx = -this.sx * 7 * near, fx = -this.sx * 20 * near, fy = -this.sy * 5 * near;
    this.mid.style.transform = `translate3d(${mx.toFixed(2)}px,0,0)`;
    this.front.style.transform = `translate3d(${fx.toFixed(2)}px,${fy.toFixed(2)}px,0)`;
    for (const f of this.follow) f.style.transform = `translate3d(${fx.toFixed(2)}px,${fy.toFixed(2)}px,0)`;

    g.setTransform(1, 0, 0, 1, 0, 0); g.clearRect(0, 0, this.cv.width, this.cv.height);
    const base = (dx = 0, dy = 0) => g.setTransform(k * this.d, 0, 0, k * this.d, (this.ox + dx) * this.d, (this.oy + dy) * this.d);
    this.flash = Math.max(0, this.flash - dt * 1.5);

    // лучи внутри портала
    base(); g.save(); g.beginPath();
    g.moveTo(CX - 560, FLOOR); g.lineTo(CX - 560, 1100); g.arc(CX + 140, 1100, 700, Math.PI, Math.PI + 1.369); g.arc(CX - 140, 1100, 700, -1.369, 0); g.lineTo(CX + 560, FLOOR); g.clip();
    g.globalCompositeOperation = 'lighter';
    const q = g.createRadialGradient(CX, 380, 60, CX, 380, 1650); q.addColorStop(0, 'rgba(255,220,150,.95)'); q.addColorStop(1, 'rgba(255,160,70,.15)'); g.fillStyle = q;
    for (const r of this.rays) {
      const a = r.a + Math.sin(t * r.s + r.p) * .09;
      g.globalAlpha = r.o * (.55 + .45 * Math.sin(t * r.s * 1.7 + r.p * 2)) + this.flash * .12;
      g.beginPath(); g.moveTo(CX, 380); g.lineTo(CX + Math.cos(a - r.w) * 1700, 380 + Math.sin(a - r.w) * 1700); g.lineTo(CX + Math.cos(a + r.w) * 1700, 380 + Math.sin(a + r.w) * 1700); g.fill();
    }
    g.restore();
    // кристалл в глубине зала
    base(-mx * .4); g.save(); g.translate(CX, 1010 + Math.sin(t * .8) * 14); g.scale(1.8, 1.8);
    g.globalCompositeOperation = 'lighter'; g.globalAlpha = .75 + .2 * Math.sin(t * 1.3); g.drawImage(GLOW, -260, -250, 520, 520);
    g.globalCompositeOperation = 'source-over'; g.globalAlpha = 1; const turn = Math.sin(t * .45) * 22;
    for (const [p, c] of [[[0, -92, -66, -14, turn, -4], '#c8781f'], [[0, -92, 66, -14, turn, -4], '#fff3cc'], [[-66, -14, turn, -4, 0, 112], '#9a5418'], [[66, -14, turn, -4, 0, 112], '#6b3410']]) {
      g.fillStyle = g.strokeStyle = c; g.lineWidth = 1.5; g.lineJoin = 'round'; g.beginPath(); g.moveTo(p[0], p[1]); g.lineTo(p[2], p[3]); g.lineTo(p[4], p[5]); g.closePath(); g.fill(); g.stroke();
    }
    g.restore();
    // дыхание света вокруг портала
    g.globalCompositeOperation = 'lighter'; g.globalAlpha = .16 + .05 * Math.sin(t * .9) + this.flash * .75;
    g.drawImage(GLOW, CX - 1500, -300, 3000, 2900); g.globalAlpha = 1; g.globalCompositeOperation = 'source-over';

    // знамёна: ткань нарезана полосами, низ колышется сильнее
    if (banner.complete && banner.naturalWidth) {
      base(mx * .5);
      for (const [x, flip] of BANNERS) {
        if (Math.abs((x - CX) * k) > this.w) continue;
        g.save(); g.translate(x, 314); g.scale(flip, 1);
        for (let y = 0; y < 766; y += 14) {
          const a = Math.max(0, y - 26) / 740, h = Math.min(14, 766 - y);
          const s = Math.sin(t * 1.5 - y * .0085 + x) * 17 * a * a + Math.sin(t * .6 + x) * 13 * a;
          const f = 1 + Math.sin(t * 1.5 - y * .0085 + x + 1.4) * .035 * a;
          g.drawImage(banner, 0, y, 284, h, -142 * f + s, y, 284 * f, h + 1.5);
        }
        g.restore();
      }
    }

    // пламя свечей
    base(fx, fy);
    FIRE.forEach(([x, y], i) => {
      const n = Math.sin(t * 9.1 + i * 2.1) * .5 + Math.sin(t * 14.7 + i * 4.3) * .3 + Math.sin(t * 3.3 + i) * .4;
      const h = 54 + n * 8, lean = Math.sin(t * 2.1 + i * 1.3) * 5 + n * 2;
      g.globalCompositeOperation = 'lighter'; g.globalAlpha = .8 + n * .13; const R = 230 + n * 18;
      g.drawImage(GLOW, x - R, y - 26 - R, R * 2, R * 2); g.globalAlpha = 1; g.globalCompositeOperation = 'source-over';
      for (const [s, c] of [[1, '#ffae3d'], [.68, '#ffe08a'], [.38, '#fffbe6']]) {
        g.fillStyle = c; g.beginPath(); g.moveTo(x + lean * s, y - 2 - h * s);
        g.bezierCurveTo(x + 6 * s, y - h * s * .7, x + 15 * s, y - h * s * .3, x, y - 1);
        g.bezierCurveTo(x - 15 * s, y - h * s * .3, x - 7 * s, y - h * s * .65, x + lean * s, y - 2 - h * s); g.fill();
      }
    });

    // пылинки в свете, расступаются перед курсором
    base(); g.globalCompositeOperation = 'lighter';
    const box = this.section.getBoundingClientRect(), qx = (pointer.px - this.ox) / k, qy = (pointer.py - box.top - this.oy) / k;
    for (const m of this.motes) {
      const dx = m.x - qx, dy = m.y - qy, r2 = dx * dx + dy * dy;
      if (r2 < 62500 && r2 > 1) { const f = (1 - r2 / 62500) * 900 * dt / Math.sqrt(r2); m.vx += dx * f; m.vy += dy * f; }
      const c = Math.exp(-dt * 1.6); m.vx *= c; m.vy *= c;
      m.x += (Math.sin(t * .5 + m.p) * 14 + m.vx) * dt; m.y += (m.vy - m.up) * dt;
      if (m.y < 100) { this.mote(m); m.y = 2150; }
      const lit = Math.max(0, 1 - Math.hypot((m.x - CX) / 1.2, m.y - 1200) / 1500);
      g.globalAlpha = Math.min(1, (.12 + lit) * (.5 + .5 * Math.sin(t * m.z + m.p)));
      g.drawImage(MOTE, m.x - m.r, m.y - m.r, m.r * 2, m.r * 2);
    }
    this.sparks = this.sparks.filter(s => (s.l -= dt / s.f) > 0);
    for (const s of this.sparks) {
      s.x += s.vx * dt; s.y += s.vy * dt; s.vy += 420 * dt; s.vx *= Math.exp(-dt * 1.4);
      g.globalAlpha = s.l; const r = s.r * (.4 + s.l * .6); g.drawImage(MOTE, s.x - r, s.y - r, r * 2, r * 2);
    }
    g.globalAlpha = 1; g.globalCompositeOperation = 'source-over';
  }
}
const scenes = [$('.hero'), $('.end')].map(s => new Scene(s));
let frame = 0, last = 0, slow = 0;
function tick(now) {
  frame = 0;
  const dt = Math.min(.05, (now - last) / 1000); last = now;
  const live = scenes.filter(s => s.visible);
  live.forEach(s => s.draw(dt));
  // слабое устройство: рисуем сцену мельче
  slow = Math.max(0, slow + (dt > .03 ? 1 : -1));
  if (slow > 45 && quality > .5) { quality *= .7; slow = 0; scenes.forEach(s => s.size()); }
  if (live.length && moving && !document.hidden) frame = requestAnimationFrame(tick);
}
function wake() { if (!frame && moving) { last = performance.now(); frame = requestAnimationFrame(tick); } }
document.addEventListener('visibilitychange', wake);
banner.onload = () => scenes.forEach(s => s.draw(0));

// ---------- показ программы ----------
const stage = $('.stage'), win = $('.win'), roll = $('.roll'), cur = $('.cur'), drop = $('.drop'), keys = $('.keys');
const caps = [$$('kbd', keys), $$('.combo kbd')];
for (const [cls, src, w, h] of [['wait', 'img/window-wait.webp', 1092, 414], ['open', 'img/window-lot.webp', 1092, 1383]]) {
  const i = new Image(w, h); i.className = cls; i.alt = ''; i.src = src; roll.append(i);
}
let run = 0, inView = false, at = [-.05, 1.42];
new IntersectionObserver(e => { inView = e.at(-1).isIntersecting; }, { threshold: .3 }).observe(stage);
const press = (i, on) => caps.forEach(c => c[i].classList.toggle('down', on));
const calm = () => { win.className = 'win'; win.dataset.on = ''; drop.classList.remove('hot'); keys.classList.remove('on'); press(0, false); press(1, false); cur.getAnimations().forEach(a => a.cancel()); };
function fly(x, y, ms, show = 1) {
  const w = stage.clientWidth, p = ([a, b]) => `translate(${a * w}px,${b * w}px)`, from = at; at = [x, y];
  const mid = [(from[0] + x) / 2 + .05, (from[1] + y) / 2 - .06];
  return cur.animate([{ transform: p(from) }, { transform: p(mid), offset: .5 }, { transform: p(at), opacity: show }], { duration: ms, easing: 'cubic-bezier(.45,0,.2,1)', fill: 'forwards' });
}
async function show(fast) {
  const id = ++run, ok = async ms => { await wait(ms); while (id === run && moving && (!inView && !fast || document.hidden)) await wait(300); return id === run; };
  calm(); if (moving) win.classList.add('off');
  if (!moving) return;
  do {
    win.classList.add('off'); win.classList.remove('lot');
    if (!fast) {
      at = [-.05, 1.42]; cur.style.opacity = 0;
      if (!await ok(500)) return;
      cur.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 250, fill: 'forwards' }); fly(-.5, 1.03, 900);
      if (!await ok(850)) return;
    }
    drop.classList.add('hot'); keys.classList.add('on');
    if (!await ok(fast ? 60 : 420)) return;
    press(0, true); if (!await ok(fast ? 90 : 190)) return;
    press(1, true); if (!await ok(130)) return;
    scenes[0].burst(); win.classList.add('busy'); win.classList.remove('off');
    if (!await ok(240)) return;
    press(0, false); press(1, false);
    if (!await ok(850)) return;
    win.classList.remove('busy'); keys.classList.remove('on'); drop.classList.remove('hot');
    fast = false;
    if (!await ok(2600)) return;
    fly(.3, 1.475, 1000); if (!await ok(1150)) return;
    win.classList.add('lot'); if (!await ok(500)) return;
    fly(.62, 1.3, 1200, 0); if (!await ok(6000)) return;
    win.classList.remove('lot'); if (!await ok(5500)) return;
  } while (moving);
}
$('.combo').addEventListener('click', () => {
  if (narrow.matches) win.scrollIntoView({ behavior: moving ? 'smooth' : 'auto', block: 'center' });
  show(true);
});
addEventListener('keydown', e => {
  if (e.altKey && e.code === 'KeyE' && !e.repeat) { e.preventDefault(); scrollTo({ top: 0, behavior: moving ? 'smooth' : 'auto' }); show(true); }
});

// ---------- награды экспедиции: читаются по порядку книги, потом встают по цене ----------
const list = $('.list'), Q = 100 / 808, ROWS = [[146, 194], [206, 282], [294, 370], [382, 458], [470, 518], [530, 606], [618, 694], [706, 782]], BOOK = [3, 0, 1, 6, 4, 5, 7, 2];
function cut(y0, y1, cls) {
  const d = document.createElement('div'); d.className = 'cut ' + cls; d.setAttribute('aria-hidden', 'true');
  d.style.height = (y1 - y0) * Q + 'cqw'; d.style.backgroundPositionY = -y0 * Q + 'cqw'; list.append(d); return d;
}
async function rewards() {
  if (!moving) return;
  $$('.cut', list).forEach(d => d.remove()); list.classList.add('live');
  cut(0, 140, '').style.top = 0; cut(790, 956, '').style.top = 790 * Q + 'cqw';
  const rows = ROWS.map(([a, b]) => { const d = cut(a, b, 'row'); d.style.top = 0; return d; });
  let y = 146;
  for (const i of BOOK) { rows[i].style.setProperty('--y', y * Q + 'cqw'); y += ROWS[i][1] - ROWS[i][0] + 12; }
  await wait(250);
  for (const i of BOOK) { rows[i].classList.add('seen'); await wait(130); }
  await wait(750);
  rows.forEach((d, i) => { d.classList.add('sort'); d.style.transitionDelay = i * 45 + 'ms'; d.style.setProperty('--y', ROWS[i][0] * Q + 'cqw'); });
  await wait(1500); rest();
}
const rest = () => { list.classList.remove('live'); $$('.cut', list).forEach(d => d.remove()); };
seen(list, rewards, .45);

// ---------- лот: раскрывается, подсветка по пунктам ----------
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
}, .35);

// ---------- режимы ----------
const LOW = 460, HIGH = 620, LOTS = [466, 472, 479, 484, 491, 496, 502, 507, 511, 518, 522, 527, 531, 538, 540, 546, 551, 556, 563, 571, 578, 589, 601, 612];
const track = $('.track'), from = $('#from'), radios = $$('.modes input'), pos = v => (v - LOW) / (HIGH - LOW) * 100 + '%';
$('.scale').hidden = false; $('.mine').style.left = pos(542.5);
const dots = LOTS.map((v, i) => { const d = document.createElement('i'); d.className = 'lotdot'; d.style.left = pos(v); d.style.setProperty('--r', [0, 1.6, .7, 2.2][i % 4]); track.append(d); return d; });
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

// ---------- остановка движения ----------
const still = $('.still');
function motion(on) {
  moving = on; document.documentElement.classList.toggle('calm', !on);
  still.textContent = on ? 'Остановить анимацию' : 'Включить анимацию';
  if (on) { wake(); show(); } else { run++; calm(); rest(); lot.classList.remove('shut'); scenes.forEach(s => s.draw(0)); }
}
still.hidden = false; still.addEventListener('click', () => motion(!moving));
reduce.addEventListener('change', () => motion(!reduce.matches));
motion(moving);

// номер последней версии; если GitHub не ответит, строка просто останется без него
fetch('https://api.github.com/repos/pavelmzs/WraeScope/releases/latest').then(r => r.ok ? r.json() : null).then(r => {
  if (r && /^v[\d.]+$/.test(r.tag_name)) $('#ver').textContent = ', версия ' + r.tag_name.slice(1);
}).catch(() => {});
}
