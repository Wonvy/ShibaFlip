"""建模工具：用"距离场"搭积木，再转成可打印的网格。"""
import numpy as np
import shapely


# ---------- 距离场积木：负数在实体内部，正数在外部 ----------
def union(*parts):
    return np.minimum.reduce(np.broadcast_arrays(*parts))


def both(*parts, r=0.6):
    """取交集，并把相交的棱边磨成半径 r 的圆角。"""
    result = parts[0]
    for part in parts[1:]:
        if r == 0:
            result = np.maximum(result, part)
        else:
            a, b = result + r, part + r
            result = np.hypot(np.maximum(a, 0), np.maximum(b, 0)) + np.minimum(np.maximum(a, b), 0) - r
    return result


def cut(solid, *holes):
    return both(solid, *[-h for h in holes])


class Space:
    def __init__(self, step, shape, size, module=None, profile=None):
        half_w, half_d, height = size
        # 错开半格，避免平面正好落在采样点上
        self.step, self.m = step, module
        low, high = np.array([-half_w - 4, -half_d - 4, -2.0]), np.array([half_w + 4, half_d + 14, height + 2])
        self.origin = low + step * 0.37
        axes = [np.arange(self.origin[i], high[i], step) for i in range(3)]
        self.x = axes[0][:, None, None]
        self.y = axes[1][None, :, None]
        self.z = axes[2][None, None, :]
        gx, gy = np.meshgrid(axes[0], axes[1], indexing="ij")
        points = shapely.points(gx, gy)

        def signed(outline):
            distance = shapely.distance(outline.exterior, points)
            return np.where(shapely.contains(outline, points), -distance, distance)[:, :, None]

        # d 是真实轮廓；profile 在拼接的一侧无限延长，所以那一侧不会被磨圆
        self.d = signed(shape)
        self.flat = module.flat if module else ()
        self.half_w = half_w
        self.profile = signed(profile) if profile is not None else self.d

    def puck(self, inset, z0, z1, r_top, r_bottom):
        middle = (z0 + z1) / 2
        r = np.where(self.z > middle, r_top, r_bottom)
        qx, qz = self.profile + inset + r, np.abs(self.z - middle) - (z1 - z0) / 2 + r
        body = np.hypot(np.maximum(qx, 0), np.maximum(qz, 0)) + np.minimum(np.maximum(qx, qz), 0) - r
        for side in self.flat:  # 拼接面：平直，只留 0.2mm 去毛刺
            body = both(body, side * self.x - self.half_w + inset, r=0.2)
        return body

    def slab(self, z0, z1):
        return np.maximum(z0 - self.z, self.z - z1)

    def rod(self, x, y, r, z0, z1, edge=0.0):
        qx = np.hypot(self.x - x, self.y - y) - r + edge
        qz = self.slab(z0, z1) + edge
        return np.hypot(np.maximum(qx, 0), np.maximum(qz, 0)) + np.minimum(np.maximum(qx, qz), 0) - edge

    def pin(self, y, z, r, x0, x1):
        """沿左右方向的圆柱，用来放磁铁。"""
        return both(np.hypot(self.y - y, self.z - z) - r, x0 - self.x, self.x - x1, r=0.3)

    def port(self, x, z, w, h, r, y0, y1):
        """朝后的圆角长方形开口。"""
        qx, qz = np.abs(self.x - x) - w / 2 + r, np.abs(self.z - z) - h / 2 + r
        flat = np.hypot(np.maximum(qx, 0), np.maximum(qz, 0)) + np.minimum(np.maximum(qx, qz), 0) - r
        return both(flat, y0 - self.y, self.y - y1)

    def port_left(self, y, z, w, h, r, x0, x1):
        """朝左的圆角长方形开口。"""
        qy, qz = np.abs(self.y - y) - w / 2 + r, np.abs(self.z - z) - h / 2 + r
        flat = np.hypot(np.maximum(qy, 0), np.maximum(qz, 0)) + np.minimum(np.maximum(qy, qz), 0) - r
        return both(flat, x0 - self.x, self.x - x1)


def mesh(field, s):
    """Surface nets：把距离场变成三角网格。返回顶点、三角形、法线。"""
    f = np.asarray(field, dtype=np.float64)
    inside = f < 0
    n = np.array(f.shape) - 1
    corners = [(i, j, k) for i in (0, 1) for j in (0, 1) for k in (0, 1)]

    def corner(a, c):
        return a[tuple(slice(o, o + m) for o, m in zip(c, n))]

    count = sum(corner(inside, c).astype(np.int8) for c in corners)
    active = (count > 0) & (count < 8)
    index = np.full(active.shape, -1, dtype=np.int64)
    index[active] = np.arange(active.sum())
    cells = np.argwhere(active)
    values = np.stack([corner(f, c)[active] for c in corners], axis=1)
    offsets = np.array(corners, dtype=float)
    total, hits = np.zeros((len(cells), 3)), np.zeros(len(cells))
    for a in range(8):
        for b in range(a + 1, 8):
            if np.abs(offsets[a] - offsets[b]).sum() != 1:
                continue
            va, vb = values[:, a], values[:, b]
            crossing = (va < 0) != (vb < 0)
            t = va[crossing] / (va[crossing] - vb[crossing])
            total[crossing] += offsets[a] + t[:, None] * (offsets[b] - offsets[a])
            hits[crossing] += 1
    vertices = s.origin + s.step * (cells + total / hits[:, None])

    gradient = np.zeros((len(cells), 3))
    for c, o in enumerate(offsets):
        gradient += values[:, c, None] * (o * 2 - 1)
    normals = gradient / np.maximum(np.linalg.norm(gradient, axis=1), 1e-9)[:, None]

    triangles = []
    for axis in range(3):
        u, v = (axis + 1) % 3, (axis + 2) % 3
        low = [slice(None)] * 3
        high = [slice(None)] * 3
        low[axis], high[axis] = slice(0, -1), slice(1, None)
        a, b = inside[tuple(low)], inside[tuple(high)]
        for flip in (False, True):
            edges = np.argwhere((a & ~b) if not flip else (~a & b))
            quad = []
            for du, dv in ((-1, -1), (0, -1), (0, 0), (-1, 0)):
                p = edges.copy()
                p[:, u] += du
                p[:, v] += dv
                quad.append(index[tuple(p.T)])
            q = np.stack(quad, axis=1)
            if flip:
                q = q[:, ::-1]
            triangles += [q[:, [0, 1, 2]], q[:, [0, 2, 3]]]
    return vertices, np.concatenate(triangles), normals


def inspect(name, vertices, triangles, expected=1):
    """确认网格封闭、朝向正确，并且是一整块。"""
    assert triangles.min() >= 0, f"{name} 超出了建模范围"
    edges = np.concatenate([triangles[:, [0, 1]], triangles[:, [1, 2]], triangles[:, [2, 0]]])
    size = len(vertices)
    forward = np.sort(edges[:, 0] * size + edges[:, 1])
    backward = np.sort(edges[:, 1] * size + edges[:, 0])
    assert np.array_equal(forward, backward), f"{name} 有破洞"
    shared = int((np.unique(forward, return_counts=True)[1] > 1).sum() // 2)
    a, b, c = (vertices[triangles[:, i]] for i in range(3))
    volume = np.einsum("ij,ij->i", a, np.cross(b, c)).sum() / 6
    assert volume > 0, f"{name} 内外翻转"
    label = np.arange(size)  # 连通块数量
    while True:
        low = np.minimum(label[edges[:, 0]], label[edges[:, 1]])
        new = label.copy()
        np.minimum.at(new, edges[:, 0], low)
        np.minimum.at(new, edges[:, 1], low)
        new = new[new]
        if np.array_equal(new, label):
            break
        label = new
    pieces = len(np.unique(label))
    assert pieces == expected, f"{name} 有 {pieces} 块，应该是 {expected} 块"
    extent = np.ptp(vertices, axis=0)
    print(f"{name}: {extent[0]:.1f} x {extent[1]:.1f} x {extent[2]:.1f} mm, "
          f"{volume / 1000:.1f} cm3, {len(triangles)} 个三角形, 共用边 {shared}")


def check_overlap(name, s, parts, items):
    """电子元件占据的空间里不能有外壳材料；外壳零件之间也不能重叠。"""
    names = list(parts)
    pairs = [(a, parts[a], b, items[b]) for a in names for b in items]
    pairs += [(a, parts[a], b, parts[b]) for i, a in enumerate(names) for b in names[i + 1:]]
    for a, fa, b, fb in pairs:
        overlap = int((both(fa, fb, r=0) < -0.05).sum())
        assert overlap == 0, f"{name}：{a} 和 {b} 重叠了约 {overlap * s.step ** 3:.1f} mm3"
    print(f"{name}装配检查通过：{len(pairs)} 组零件互不干涉")


def write_stl(path, vertices, triangles):
    data = np.zeros(len(triangles), dtype=[("n", "<f4", 3), ("v", "<f4", (3, 3)), ("a", "<u2")])
    corners = vertices[triangles]
    normal = np.cross(corners[:, 1] - corners[:, 0], corners[:, 2] - corners[:, 0])
    data["n"] = normal / np.maximum(np.linalg.norm(normal, axis=1), 1e-12)[:, None]
    data["v"] = corners
    with open(path, "wb") as file:
        file.write(b"ShibaFlip".ljust(80, b"\0") + np.uint32(len(triangles)).tobytes() + data.tobytes())
