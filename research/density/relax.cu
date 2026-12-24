// Each thread relaxes one complete placement. Relative offsets index a
// pair table shared by every sample. The last pass counts residual overlaps.
__device__ unsigned next_u(unsigned &s) {
  s ^= s << 13;
  s ^= s >> 17;
  s ^= s << 5;
  return s;
}
__device__ int clamp_pos(int v, int a, int b) { return min(max(v, a), b); }
extern "C" __global__ void pack_groups(int n, int range, int budget,
                                       unsigned seed, const int *rect,
                                       const int *arcs, const int *first,
                                       const int *penalty, const int *frames,
                                       int *result) {
  const int id = blockIdx.x * blockDim.x + threadIdx.x;
  if (id >= budget)
    return;
  unsigned state = (id + 7u) * 0x9e3779b9u ^ (seed + 1024) * 0x4c957f2du;
  const int *frame = frames;
  const int w = frame[0], h = frame[1], narrow = frame[2], shortfall = frame[3];
  const int span = 2 * range + 1;
  const int blend = next_u(state) % 7,
            tension = (next_u(state) % 6) * (id % 3 == 0 ? 5 : 1);
  int x[32], y[32];
  for (int k = 0; k < n; k++) {
    const int *r = rect + 8 * k;
    int dx = -(narrow * (r[0] + r[1]) + w) / (2 * w);
    int dy = -(shortfall * (r[2] + r[3]) + h) / (2 * h);
    int rad = 1 + min((int)(id % 6), 4);
    if (next_u(state) % 4) {
      dx += next_u(state) % (rad * 2 + 1) - rad;
      dy += next_u(state) % (rad * 2 + 1) - rad;
    }
    if ((next_u(state) % 16) == 1) {
      dx = next_u(state) % range - range / 2;
      dy = next_u(state) % range - range / 2;
    }
    x[k] =
        clamp_pos(dx, max(-range / 2, 1 - r[0]), min(range / 2, w - 2 - r[1]));
    y[k] = clamp_pos(dy, max(-range / 2, -r[2]), min(range / 2, h - 1 - r[3]));
  }
  int bad = 0, soft = 0, wire = 0, moved = 0;
  for (int step = 0; step < 10; step++) {
    int offset = next_u(state) % n;
    for (int ix = 0; ix < n; ix++) {
      int i = (ix + offset) % n;
      const int *r = rect + 8 * i;
      int cost = 0x7fffffff, bx = x[i], by = y[i], bc = 0, bs = 0, bw = 0;
      int trials = step == 9 ? 1 : 16;
      for (int a = 0; a < trials; a++) {
        int dx = x[i], dy = y[i];
        if (a > 0 && a <= 8) {
          int t = a - 1 + (a >= 5);
          dx += (t % 3) - 1;
          dy += t / 3 - 1;
        } else if (a == 9) {
          dx = 0;
          dy = 0;
        } else if (a >= 10) {
          int r1 = step < 6 ? 6 : 3;
          dx += next_u(state) % (2 * r1 + 1) - r1;
          dy += next_u(state) % (2 * r1 + 1) - r1;
        }
        dx = clamp_pos(dx, max(-range / 2, 1 - r[0]),
                       min(range / 2, w - 2 - r[1]));
        dy =
            clamp_pos(dy, max(-range / 2, -r[2]), min(range / 2, h - 1 - r[3]));
        int c = 0, b = 0;
        for (int j = 0; j < n; j++) {
          if (i == j)
            continue;
          const int q =
              penalty[((i * n + j) * span + (dy - y[j] + range)) * span +
                      (dx - x[j] + range)];
          c += (q >> 16);
          b += q & 65535;
        }
        int dist = 0;
        for (int k = first[i]; k < first[i + 1]; k++) {
          const int *e = arcs + 5 * k;
          int j = e[0];
          int u = e[1] + dx - (j >= 0 ? x[j] : 0);
          int v = e[2] + dy - (j >= 0 ? y[j] : 0);
          dist += e[3] * (abs(u) + ((j >= 0) ? abs(v) : 0));
        }
        b += max(0, 1 - r[2] - dy) * r[4] + max(0, 2 - h + r[3] + dy) * r[5];
        b += max(0, 3 - r[0] - dx) * r[6] + max(0, 4 - w + r[1] + dx) * r[7];
        int key = c * 10000 + b * blend + dist + (abs(dx) + abs(dy)) * tension;
        if (step < 4)
          key += next_u(state) % 60;
        if (key < cost) {
          cost = key;
          bx = dx;
          by = dy;
          bc = c;
          bs = b;
          bw = dist;
        }
      }
      x[i] = bx;
      y[i] = by;
      if (step == 9) {
        bad += bc;
        soft += bs;
        wire += bw;
        moved += abs(bx) + abs(by);
      }
    }
  }
  int *out = result + id * (2 * n + 4);
  out[0] = bad;
  out[1] = soft;
  out[2] = wire;
  out[3] = moved;
  for (int k = 0; k < n; k++) {
    out[4 + k * 2] = x[k];
    out[5 + k * 2] = y[k];
  }
}
