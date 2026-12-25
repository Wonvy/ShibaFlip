// 自动布线：0.1mm 网格，顶层和底层走线，中间两层是整面的地。
// 所有线先允许互相重叠，再一轮轮加价重排，直到没有冲突。
// 用法： node route.js 焊盘.json 走线.json
"use strict";
const fs = require("fs");
const job = JSON.parse(fs.readFileSync(process.argv[2], "utf8"));
const G = 0.1, CLEAR = 0.15, EDGE = 0.35, VIA_R = 0.3;
const USB_W = 0.28, USB_PITCH = 0.5;                    // 约 90 欧姆差分（7628 四层板）
const WIDTHS = [0.2, 0.28, 0.6, 1.0];
const PAIR = WIDTHS.length, VIA = PAIR + 1;              // 另外两种"线宽"：一对差分线、过孔
const HALF = [...WIDTHS.map(w => w / 2), (USB_PITCH + USB_W) / 2, VIA_R];
const [bx1, bx2, by1, by2] = job.board;
const X0 = bx1 - 0.5, Y0 = by1 - 0.5;
const W = Math.round((bx2 + 0.5 - X0) / G) + 1, H = Math.round((by2 + 0.5 - Y0) / G) + 1, N = W * H;
const toX = i => X0 + (i % W) * G, toY = i => Y0 + Math.floor(i / W) * G;
const cell = (x, y) => Math.round((y - Y0) / G) * W + Math.round((x - X0) / G);
const FREE = 0, WALL = -1;
const names = ["", ...new Set(job.pads.map(p => p.net).filter(Boolean))];
const id = Object.fromEntries(names.map((n, i) => [n, i]));

// ---------- 固定障碍：fixed[规格][层][格子] = 0 空 / 网络号 / -1 谁都不能走 ----------
const fixed = HALF.map(() => [new Int16Array(N), new Int16Array(N)]);
function claim(map, i, owner) { map[i] = map[i] === FREE || map[i] === owner ? owner : WALL; }
function rectDistance(x, y, p) {
  if (p.round) return Math.hypot(x - p.x, y - p.y) - p.w / 2;
  const dx = Math.max(Math.abs(x - p.x) - p.w / 2, 0), dy = Math.max(Math.abs(y - p.y) - p.h / 2, 0);
  return Math.hypot(dx, dy);
}
function around(p, reach, visit) {
  const c1 = Math.max(0, Math.floor((p.x - p.w / 2 - reach - X0) / G)), c2 = Math.min(W - 1, Math.ceil((p.x + p.w / 2 + reach - X0) / G));
  const r1 = Math.max(0, Math.floor((p.y - p.h / 2 - reach - Y0) / G)), r2 = Math.min(H - 1, Math.ceil((p.y + p.h / 2 + reach - Y0) / G));
  for (let r = r1; r <= r2; r++) for (let c = c1; c <= c2; c++) {
    const i = r * W + c, d = rectDistance(toX(i), toY(i), p);
    if (d < reach) visit(i, d);
  }
}
function inside(x, y, pts) {
  let hit = false;
  for (let i = 0, j = pts.length - 1; i < pts.length; j = i++) {
    const [xi, yi] = pts[i], [xj, yj] = pts[j];
    if ((yi > y) !== (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi) hit = !hit;
  }
  return hit;
}
function polygonDistance(x, y, pts) {
  if (inside(x, y, pts)) return 0;
  let best = 1e9;
  for (let i = 0, j = pts.length - 1; i < pts.length; j = i++) {
    const [ax, ay] = pts[j], [cx, cy] = pts[i], dx = cx - ax, dy = cy - ay;
    const t = Math.max(0, Math.min(1, ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy || 1)));
    best = Math.min(best, Math.hypot(x - ax - t * dx, y - ay - t * dy));
  }
  return best;
}
function edgeDistance(x, y) {                            // 到板边的距离，板内为正
  const r = job.radius, cx = (bx1 + bx2) / 2, cy = (by1 + by2) / 2;
  const qx = Math.abs(x - cx) - (bx2 - bx1) / 2 + r, qy = Math.abs(y - cy) - (by2 - by1) / 2 + r;
  return r - Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) - Math.min(Math.max(qx, qy), 0);
}
for (let k = 0; k < HALF.length; k++) {
  for (let i = 0; i < N; i++) if (edgeDistance(toX(i), toY(i)) < EDGE + HALF[k]) fixed[k][0][i] = fixed[k][1][i] = WALL;
  for (const p of job.pads) {
    const owner = p.net ? id[p.net] : WALL, reach = HALF[k] + CLEAR + (p.through && !p.net ? 0.12 : 0);
    for (const layer of p.through ? [0, 1] : [0]) around(p, reach, i => claim(fixed[k][layer], i, owner));
    if (k === VIA) around(p, VIA_R + 0.1, i => { fixed[k][0][i] = fixed[k][1][i] = WALL; });  // 过孔不打在焊盘上
  }
  for (const z of job.keepouts) {
    const xs = z.points.map(p => p[0]), ys = z.points.map(p => p[1]), reach = HALF[k] + 0.05;
    const box = { x: (Math.min(...xs) + Math.max(...xs)) / 2, y: (Math.min(...ys) + Math.max(...ys)) / 2, w: Math.max(...xs) - Math.min(...xs), h: Math.max(...ys) - Math.min(...ys) };
    around(box, reach + 0.01, i => {
      if (polygonDistance(toX(i), toY(i), z.points) > reach) return;
      if (z.front) fixed[k][0][i] = WALL;
      if (z.back) fixed[k][1][i] = WALL;
    });
  }
}

// ---------- 已走的线：used[规格][层][格子] = 被多少铜占着 ----------
const used = HALF.map(() => [new Uint16Array(N), new Uint16Array(N)]);
const history = [new Float32Array(N), new Float32Array(N)];
const discs = new Map();
function disc(radius, fx = 0, fy = 0) {                   // fx、fy：圆心偏离格点多少
  const key = `${radius.toFixed(3)},${fx.toFixed(2)},${fy.toFixed(2)}`;
  if (!discs.has(key)) {
    const list = [], n = Math.ceil(radius / G) + 1;
    for (let r = -n; r <= n; r++) for (let c = -n; c <= n; c++) if (Math.hypot(r * G - fy, c * G - fx) < radius - 1e-6) list.push([r, c]);
    discs.set(key, list);
  }
  return discs.get(key);
}
function stamp(copper, sign) {                           // copper: [{layer, x, y, half}]
  for (const { layer, x, y, half } of copper) {
    const c0 = Math.round((x - X0) / G), r0 = Math.round((y - Y0) / G), fx = x - X0 - c0 * G, fy = y - Y0 - r0 * G;
    for (let k = 0; k < HALF.length; k++) for (const [dr, dc] of disc(half + CLEAR + HALF[k], fx, fy)) {
      const r = r0 + dr, c = c0 + dc;
      if (r >= 0 && r < H && c >= 0 && c < W) used[k][layer][r * W + c] += sign;
    }
  }
}

// ---------- 最短路搜索 ----------
const DIRS = [[0, 1], [1, 1], [1, 0], [1, -1], [0, -1], [-1, -1], [-1, 0], [-1, 1]];
const STEP = DIRS.map(([r, c]) => r * W + c), LENGTH = DIRS.map(([r, c]) => Math.hypot(r, c));
const best = new Float32Array(2 * N), parent = new Int32Array(2 * N), heading = new Int8Array(2 * N), mark = new Int32Array(2 * N), closed = new Int32Array(2 * N);
let round = 0;
class Heap {
  constructor() { this.key = []; this.value = []; }
  push(k, v) {
    const { key, value } = this; let i = key.length; key.push(k); value.push(v);
    while (i) { const p = (i - 1) >> 1; if (key[p] <= k) break; key[i] = key[p]; value[i] = value[p]; i = p; }
    key[i] = k; value[i] = v;
  }
  pop() {
    const { key, value } = this, top = value[0], k = key.pop(), v = value.pop(), n = key.length;
    if (n) {
      let i = 0;
      for (;;) { let c = 2 * i + 1; if (c >= n) break; if (c + 1 < n && key[c + 1] < key[c]) c++; if (key[c] >= k) break; key[i] = key[c]; value[i] = value[c]; i = c; }
      key[i] = k; value[i] = v;
    }
    return top;
  }
}
// starts / goals 是 层*N+格子 的列表；goals 为 null 表示"找一个能打过孔的地方"
function search({ starts, goals, kind, owners, price, viaCost = 35 }) {
  round++;
  const heap = new Heap(), allowed = v => v === FREE || owners.includes(v);
  const goal = goals && new Set(goals);
  let gx1 = 1e9, gx2 = -1e9, gy1 = 1e9, gy2 = -1e9;
  if (goals) for (const g of goals) { const i = g % N, c = i % W, r = (i / W) | 0; gx1 = Math.min(gx1, c); gx2 = Math.max(gx2, c); gy1 = Math.min(gy1, r); gy2 = Math.max(gy2, r); }
  const guess = i => {
    if (!goals) return 0;
    const c = i % W, r = (i / W) | 0, dx = Math.max(gx1 - c, c - gx2, 0), dy = Math.max(gy1 - r, r - gy2, 0);
    return Math.max(dx, dy) + 0.4142 * Math.min(dx, dy);
  };
  const soft = (k, layer, i) => (used[k][layer][i] ? price * (1 + history[layer][i]) : 0) + history[layer][i] * 0.5;
  const viaPrice = i => {
    if (!allowed(fixed[VIA][0][i]) || !allowed(fixed[VIA][1][i])) return Infinity;
    return used[VIA][0][i] || used[VIA][1][i] ? price * 3 * (1 + history[0][i] + history[1][i]) : 0;
  };
  for (const s of starts) { best[s] = 0; mark[s] = round; parent[s] = -1; heading[s] = -1; heap.push(guess(s % N), s); }
  let found = -1, foundCost = Infinity;
  while (heap.key.length) {
    if (heap.key[0] >= foundCost) break;
    const s = heap.pop();
    if (closed[s] === round) continue;
    closed[s] = round;
    const layer = s >= N ? 1 : 0, i = s - layer * N, g = best[s], from = heading[s];
    if (goal && goal.has(s)) { found = s; break; }
    if (!goals) { const total = g + viaPrice(i); if (total < foundCost) { foundCost = total; found = s; } }
    for (let d = 0; d < 8; d++) {
      let turn = 0;
      if (from >= 0) { turn = Math.abs(d - from); if (turn > 4) turn = 8 - turn; }
      if (turn > 2) continue;
      const j = i + STEP[d], t = layer * N + j;
      if (j < 0 || j >= N || closed[t] === round || !allowed(fixed[kind][layer][j])) continue;
      const cost = g + LENGTH[d] + turn * 1.5 + soft(kind, layer, j);
      if (mark[t] !== round || cost < best[t] - 1e-4) { mark[t] = round; best[t] = cost; parent[t] = s; heading[t] = d; heap.push(cost + guess(j), t); }
    }
    if (goals) {
      const t = (1 - layer) * N + i;
      if (closed[t] !== round && allowed(fixed[kind][1 - layer][i])) {
        const cost = g + viaCost + viaPrice(i);
        if (cost < Infinity && (mark[t] !== round || cost < best[t] - 1e-4)) { mark[t] = round; best[t] = cost; parent[t] = s; heading[t] = -1; heap.push(cost + guess(i), t); }
      }
    }
  }
  if (found < 0) return null;
  const path = [];
  for (let s = found; s >= 0; s = parent[s]) path.push(s);
  return path.reverse();
}

// ---------- 差分线对 ----------
// 线对转弯不能太急，所以每个格子还要区分"从哪个方向来"
const best8 = new Float32Array(8 * N), parent8 = new Int32Array(8 * N), mark8 = new Int32Array(8 * N), closed8 = new Int32Array(8 * N);
function searchPair(start, startDir, end, endDir, owners, price) {
  round++;
  const heap = new Heap(), ex = end % W, ey = (end / W) | 0, goal = end * 8 + endDir;
  const guess = i => { const dx = Math.abs(i % W - ex), dy = Math.abs(((i / W) | 0) - ey); return Math.max(dx, dy) + 0.4142 * Math.min(dx, dy); };
  const map = fixed[PAIR][0], busy = used[PAIR][0], old = history[0];
  best8[start * 8 + startDir] = 0; mark8[start * 8 + startDir] = round; parent8[start * 8 + startDir] = -1;
  heap.push(guess(start), start * 8 + startDir);
  while (heap.key.length) {
    const s = heap.pop();
    if (closed8[s] === round) continue;
    closed8[s] = round;
    if (s === goal) {
      const path = [];
      for (let q = s; q >= 0; q = parent8[q]) if (path[path.length - 1] !== q >> 3) path.push(q >> 3);
      return path.reverse();
    }
    const i = s >> 3, from = s & 7;
    for (const turn of [0, 1, 7]) {
      const d = (from + turn) % 8, j = turn ? i : i + STEP[d], t = j * 8 + d;   // 原地转 45 度，或向前一格
      if (j < 0 || j >= N || closed8[t] === round) continue;
      const v = map[j];
      if (v !== FREE && !owners.includes(v)) continue;
      const cost = best8[s] + (turn ? 6 : LENGTH[d] + (busy[j] ? price * (1 + old[j]) : 0) + old[j] * 0.5);
      if (mark8[t] !== round || cost < best8[t] - 1e-4) { mark8[t] = round; best8[t] = cost; parent8[t] = s; heap.push(cost + guess(j), t); }
    }
  }
  return null;
}
const pad = (ref, number) => job.pads.find(p => p.ref === ref && p.pad === number);
const part = ref => { const l = job.pads.filter(p => p.ref === ref), xs = l.map(p => p.x), ys = l.map(p => p.y); return [(Math.min(...xs) + Math.max(...xs)) / 2, (Math.min(...ys) + Math.max(...ys)) / 2]; };
const COMPASS = { E: [1, 0], N: [0, 1], W: [-1, 0], S: [0, -1] };
function portal(end) {                                   // 线对的起止点：离开焊盘一小段
  if (typeof end[0] === "number") return { x: end[0], y: end[1], dir: COMPASS[end[2]] };
  const [a, b] = [pad(end[0], end[1]), pad(end[0], end[2])], [cx, cy] = part(end[0]);
  const x = (a.x + b.x) / 2, y = (a.y + b.y) / 2;
  const dir = Math.abs(a.x - b.x) > Math.abs(a.y - b.y) ? [0, Math.sign(y - cy)] : [Math.sign(x - cx), 0];
  const out = (dir[0] ? a.w : a.h) / 2 + 0.65;
  return { x: x + dir[0] * out, y: y + dir[1] * out, dir };
}
const dirIndex = (x, y) => DIRS.findIndex(([r, c]) => r === y && c === x);
const LEAD = 0.3;
const pairs = job.pairs.map(([name, from, to]) => {
  const a = portal(from), b = portal(to);
  const start = cell(a.x + a.dir[0] * LEAD, a.y + a.dir[1] * LEAD), end = cell(b.x + b.dir[0] * LEAD, b.y + b.dir[1] * LEAD);
  // 哪根在前进方向的左边：看起点焊盘；起点没有焊盘就看终点
  const chip = typeof from[0] === "string" ? [from, a.dir, 1] : [to, b.dir, -1];
  const p = pad(chip[0][0], chip[0][1]), n = pad(chip[0][0], chip[0][2]);
  const plusLeft = Math.sign((p.x - n.x) * -chip[1][1] + (p.y - n.y) * chip[1][0]) * chip[2];
  const e = typeof to[0] === "string" ? [pad(to[0], to[1]), pad(to[0], to[2])] : null;
  if (e && typeof from[0] === "string") {
    const other = -Math.sign((e[0].x - e[1].x) * -b.dir[1] + (e[0].y - e[1].y) * b.dir[0]);
    if (other !== plusLeft) console.log(`  注意：${name} 两端的正负顺序相反，需要交叉一次`);
  }
  return { name, a, b, start, end, plusLeft, copper: { DP: [], DM: [] }, lines: null };
});
function offset(points, distance) {                      // 把折线向左平移
  const unit = [];
  for (let i = 1; i < points.length; i++) { const dx = points[i][0] - points[i - 1][0], dy = points[i][1] - points[i - 1][1], l = Math.hypot(dx, dy); unit.push([dx / l, dy / l]); }
  return points.map(([x, y], i) => {
    const u = unit[Math.max(0, i - 1)], v = unit[Math.min(unit.length - 1, i)];
    const nx = -(u[1] + v[1]), ny = u[0] + v[0], k = distance * 2 / (nx * nx + ny * ny);
    return [x + nx * k, y + ny * k];
  });
}
function corners(points) {                               // 去掉同一直线上的中间点
  return points.filter((p, i) => {
    if (!i || i === points.length - 1) return true;
    const a = points[i - 1], b = points[i + 1];
    return Math.abs((p[0] - a[0]) * (b[1] - p[1]) - (p[1] - a[1]) * (b[0] - p[0])) > 1e-9;
  });
}
function samples(points, layer, half) {
  const out = [];
  for (let i = 1; i < points.length; i++) {
    const [ax, ay] = points[i - 1], [cx, cy] = points[i], n = Math.max(1, Math.ceil(Math.hypot(cx - ax, cy - ay) / G));
    for (let k = i > 1 ? 1 : 0; k <= n; k++) out.push({ layer, x: ax + (cx - ax) * k / n, y: ay + (cy - ay) * k / n, half });
  }
  return out;
}
function routePair(pair, price) {
  for (const s of ["DP", "DM"]) stamp(pair.copper[s], -1);
  const own = ["DP", "DM"].map(s => id[`${pair.name}_${s}`]);
  const [ax, ay] = pair.a.dir, [bx, by] = pair.b.dir;
  const path = searchPair(pair.start, dirIndex(ax, ay), pair.end, dirIndex(-bx, -by), own, price);
  if (!path) throw new Error(`线对 ${pair.name} 没有通路`);
  const snap = (p, c) => p.dir[0] ? [p.x, toY(c)] : [toX(c), p.y];
  pair.path = path;
  const middle = corners([snap(pair.a, pair.start), ...path.map(i => [toX(i), toY(i)]), snap(pair.b, pair.end)]);
  pair.lines = { DP: offset(middle, pair.plusLeft * USB_PITCH / 2), DM: offset(middle, -pair.plusLeft * USB_PITCH / 2) };
  for (const s of ["DP", "DM"]) { pair.copper[s] = samples(pair.lines[s], 0, USB_W / 2); stamp(pair.copper[s], 1); }
}

// ---------- 普通网络 ----------
const POWER = { "5V": 3, VOUT: 3, "3V3": 1, HUB_3V3: 1 };
const goalWidth = net => net in POWER ? POWER[net] : net.startsWith("VBUS_") ? 2 : /_D[PM]$/.test(net) ? 1 : 0;
function padCells(p) {
  const out = [];
  const inset = 2 * Math.max(0.1, 0.12 * Math.min(p.w, p.h));   // 焊盘是圆角的，线要伸进去一点
  const inner = { ...p, w: Math.max(p.w - inset, 0.06), h: Math.max(p.h - inset, 0.06) };
  around(inner, 0.001, i => { for (const l of p.through ? [0, 1] : [0]) out.push(l * N + i); });
  if (!out.length) for (const l of p.through ? [0, 1] : [0]) out.push(l * N + cell(p.x, p.y));
  return out;
}
const nets = [];
for (const name of names.slice(1)) {
  const pads = job.pads.filter(p => p.net === name);
  if (name === "GND") {
    for (const p of pads) if (!p.through) nets.push({ name, ground: true, pads: [p], limit: Math.min(p.w, p.h) >= 0.6 ? 1 : 0, copper: [], size: 0, title: `GND ${p.ref}.${p.pad}` });
    continue;
  }
  const size = Math.max(...pads.map(p => p.x)) - Math.min(...pads.map(p => p.x)) + Math.max(...pads.map(p => p.y)) - Math.min(...pads.map(p => p.y));
  nets.push({ name, pads, copper: [], size: size + (/_D[PM]$/.test(name) ? -1000 : 0), title: name });
}
nets.sort((a, b) => a.size - b.size);
function routeNet(net, price) {
  stamp(net.copper, -1);
  net.copper = []; net.tracks = []; net.vias = [];
  const owner = [id[net.name]];
  const own = pairs.filter(p => net.name === `${p.name}_DP` || net.name === `${p.name}_DM`), sign = net.name.slice(-2);
  for (const p of own) stamp(p.copper[sign], -1);        // 自己的线对不算障碍
  const add = (path, kind) => {
    let run = [path[0]];
    const flush = () => {
      if (run.length > 1) {
        const layer = run[0] >= N ? 1 : 0, pts = corners(run.map(s => [toX(s % N), toY(s % N)]));
        net.tracks.push({ layer, width: WIDTHS[kind], points: pts });
      }
    };
    for (let i = 0; i < path.length; i++) {
      const s = path[i];
      net.copper.push({ layer: s >= N ? 1 : 0, x: toX(s % N), y: toY(s % N), half: HALF[kind] });
      if (i && s % N === path[i - 1] % N) { flush(); run = []; addVia(s % N); }
      if (i) run.push(s);
    }
    flush();
  };
  const addVia = i => { net.vias.push(i); for (const layer of [0, 1]) net.copper.push({ layer, x: toX(i), y: toY(i), half: VIA_R }); };
  if (net.ground) {
    const path = search({ starts: padCells(net.pads[0]), goals: null, kind: net.limit, owners: owner, price });
    if (!path) throw new Error(`${net.title} 附近没有地方打过孔`);
    add(path, net.limit); addVia(path[path.length - 1] % N);
  } else {
    const want = goalWidth(net.name);
    // 每个"岛"是一组已经连好的格子；线对的两个端点算同一个岛
    const islands = net.pads.map(p => ({ cells: padCells(p), fit: WIDTHS.findLastIndex(w => w <= Math.min(p.w, p.h) + 0.01) }));
    for (const p of own) {
      const line = p.lines[sign], ends = [line[0], line[line.length - 1]];
      islands.push({ cells: ends.map(([x, y]) => cell(x, y)), fit: 1, ends });
    }
    for (const i of islands) i.fit = Math.min(want, Math.max(i.fit, 0));
    islands.sort((a, b) => b.fit - a.fit);
    let tree = islands.shift();
    while (islands.length) {
      const width = Math.min(tree.fit, islands[0].fit), group = islands.filter(i => i.fit === islands[0].fit);
      const path = search({ starts: tree.cells, goals: group.flatMap(i => i.cells), kind: width, owners: owner, price, viaCost: own.length ? 60 : 35 });
      if (!path) throw new Error(`${net.title} 没有通路`);
      add(path, width);
      const last = path[path.length - 1], hit = group.find(i => i.cells.includes(last));
      islands.splice(islands.indexOf(hit), 1);
      tree = { cells: [...new Set([...tree.cells, ...hit.cells, ...path])], fit: tree.fit };
    }
    // 线对端点不在网格上，补一小段
    for (const p of own) for (const [x, y] of [p.lines[sign][0], p.lines[sign].at(-1)]) {
      const i = cell(x, y); net.tracks.push({ layer: 0, width: USB_W, points: [[toX(i), toY(i)], [x, y]] });
    }
  }
  for (const p of own) stamp(p.copper[sign], 1);
  stamp(net.copper, 1);
}
function kindOf(half) { return HALF.indexOf(half); }
function conflicts() {
  let bad = [];
  const look = (title, copper, more = []) => {
    stamp(copper, -1); for (const m of more) stamp(m, -1);
    let hit = 0;
    for (const c of copper) {
      const i = cell(c.x, c.y);
      // 不在格点上的线，周围四个格子都被占才算冲突，避免取整误判；最终以 KiCad 检查为准
      const map = used[kindOf(c.half)][c.layer], fx = (c.x - X0) / G, fy = (c.y - Y0) / G;
      const near = [Math.floor(fx + 0.01), Math.ceil(fx - 0.01)].flatMap(a => [Math.floor(fy + 0.01), Math.ceil(fy - 0.01)].map(b => b * W + a));
      if (near.every(j => map[j])) { hit++; for (const [dr, dc] of disc(0.25)) { const j = i + dr * W + dc; if (j >= 0 && j < N) history[c.layer][j] += 0.6; } }
    }
    stamp(copper, 1); for (const m of more) stamp(m, 1);
    if (hit) bad.push(title);
  };
  for (const net of nets) look(net.title, net.copper, pairs.filter(p => net.name.slice(0, -3) === p.name && /_D[PM]$/.test(net.name)).map(p => p.copper[net.name.slice(-2)]));
  for (const p of pairs) for (const s of ["DP", "DM"]) look(`${p.name} 线对`, p.copper[s], [p.copper[s === "DP" ? "DM" : "DP"], ...nets.filter(n => n.name === `${p.name}_${s}`).map(n => n.copper)]);
  return [...new Set(bad)];
}

let price = 2, bad = [];
const began = Date.now(), SECONDS = Number(process.argv[4] || 50);
for (let pass = 1; !(Date.now() - began > SECONDS * 1000); pass++) {
  const all = pass <= 2 || pass % 6 === 0;                // 每隔几轮全部重排一次，免得卡在死角
  for (const p of pairs) if (all || bad.includes(`${p.name} 线对`)) routePair(p, price);
  for (const n of nets) if (all || bad.includes(n.title) || bad.includes(`${n.name.slice(0, -3)} 线对`)) routeNet(n, price);
  bad = conflicts();
  if (pass < 4 || pass % 5 === 1 || !bad.length) console.log(`  第 ${pass} 轮：${bad.length} 处冲突 (${((Date.now() - began) / 1000).toFixed(0)} 秒) ${bad.slice(0, 12).join("、")}`);
  if (!bad.length) break;
  price = Math.min(price * 1.35, 400);
}
const tracks = [], vias = [];
const mm = v => Math.round(v * 1e4) / 1e4;
const write = (net, layer, width, pts) => { for (let i = 1; i < pts.length; i++) if (Math.hypot(pts[i][0] - pts[i - 1][0], pts[i][1] - pts[i - 1][1]) > 1e-4) tracks.push([net, "FB"[layer], width, ...pts[i - 1].map(mm), ...pts[i].map(mm)]); };
for (const n of nets) { for (const t of n.tracks) write(n.name, t.layer, t.width, t.points); for (const v of n.vias) vias.push([n.name, mm(toX(v)), mm(toY(v))]); }
const length = pts => pts.slice(1).reduce((s, p, i) => s + Math.hypot(p[0] - pts[i][0], p[1] - pts[i][1]), 0);
for (const p of pairs) for (const s of ["DP", "DM"]) write(`${p.name}_${s}`, 0, USB_W, p.lines[s]);
for (const p of pairs) console.log(`  ${p.name}：${length(p.lines.DP).toFixed(1)} mm，相差 ${Math.abs(length(p.lines.DP) - length(p.lines.DM)).toFixed(2)} mm`);
// 空地上补一些接地过孔，把四层地连成一体
const ground = id.GND;
for (let y = by1 + 2; y < by2; y += 6) for (let x = bx1 + 2; x < bx2; x += 6) {
  const i = cell(x, y), ok = [0, 1].every(l => [FREE, ground].includes(fixed[VIA][l][i]) && !used[VIA][l][i]);
  if (ok) { vias.push(["GND", mm(toX(i)), mm(toY(i))]); stamp([0, 1].map(layer => ({ layer, x: toX(i), y: toY(i), half: VIA_R })), 1); }
}
fs.writeFileSync(process.argv[3], JSON.stringify({ tracks, vias, unresolved: bad }));
if (bad.length) { console.log(`布线没有完成：${bad.join("、")}`); process.exit(1); }
