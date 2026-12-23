// One distance field per root. A label packs cost and edge index so concurrent
// equal-cost relaxations select the same path on every launch.
extern "C" __global__ void relax(
    const int n, const int n_inputs, const int pass,
    const int *offset, const int *targets,
    const int *cost, unsigned long long *labels, const int *front, int *next, int *changed)
{
    const int node = blockIdx.x * blockDim.x + threadIdx.x;
    if (node >= n) return;
    const int row = blockIdx.y;
    const int base = n * row;
    if (!front[base + node]) return;
    const int ix = (row >= n_inputs) * (n + 1) + node;
    const int price = atomicAdd(&labels[base + node], 0ULL) >> 32;
    for (int e = offset[ix]; e < offset[ix + 1]; ++e) {
        int id = targets[2 * e + 1];
        int c = cost[id];
        if (c >= 0x1fffffff) continue;
        int to = base + targets[2 * e];
        unsigned long long label = ((unsigned long long)(price + c) << 32) | id;
        auto old = atomicMin(&labels[to], label);
        if ((old >> 32) > (label >> 32)) {
            atomicExch(&next[to], 1);
            atomicExch(changed + pass, 1);
        }
    }
}

extern "C" __global__ void price_meets(
    const int n, const int count, const int n_inputs,
    const int *meet, const unsigned long long *labels, const int *price, int *result)
{
    const int j = blockIdx.x * blockDim.x + threadIdx.x;
    if (j >= count) return;
    const int row = blockIdx.y;
    const int *m = meet + j * 5;
    const int a = labels[m[0] * n + m[1]] >> 32;
    const int b = labels[m[2] * n + m[3]] >> 32;
    const int c = labels[(n_inputs + row) * n + m[4]] >> 32;
    result[row * count + j] = a + b + c + price[m[4]];
}
