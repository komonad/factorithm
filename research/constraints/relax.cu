// One block owns a complete assignment. Lanes price alternative poses
// against the current neighbours and reduce ties in ascending pose order.
__device__ unsigned mix(unsigned x) {
    x ^= x >> 16;
    x *= 0x7feb352du;
    x ^= x >> 15;
    x *= 0x846ca68bu;
    return x ^ (x >> 16);
}

__device__ long long contribution(int value, int forbidden, int penalty) {
    return value == forbidden ? penalty : value;
}

extern "C" __global__ void relax(
    int count, int sweeps, unsigned seed, int blocked,
    const int *offset, const int *unary,
    const int *start, const int2 *edges, const int *table,
    int hints, const int *prior, int *out, long long *scores) {
    int t = threadIdx.x;
    int sample = blockIdx.x;
    extern __shared__ int chosen[];
    __shared__ long long halves[2];
    unsigned rng = mix(seed ^ ((sample+1)*0x9e3779b9u));
    for (int i=t; i<count; i+=64) {
        int size = offset[i+1]-offset[i];
        unsigned u = mix(rng+i);
        int v = u % size;
        if (hints && sample%3 && (u>>16)%8 > sample%4) {
            v = prior[(sample%hints)*count+i];
        }
        chosen[i] = v;
    }
    __syncthreads();

    for (int pass=0; pass<sweeps; ++pass) {
        unsigned iteration = mix(rng + pass);
        int penalty = pass+2 >= sweeps ? (1 << 27) : 48 << (pass > 12 ? 12 : pass);
        int noise = pass+2 >= sweeps ? 0 : (16 << (sample%5)) / (1 + pass);
        for (int j=0; j<count; j++) {
            int step = (iteration&1) ? j : count-j-1;
            int i = ((iteration>>1) + step) % count;
            int size = offset[i+1]-offset[i];
            if (size==1) continue;
            long long key = 0x7fffffffffffffffLL;
            if (t<size) {
                long long cost = contribution(unary[offset[i]+t], blocked, penalty);
                for(int a=start[i]; a<start[i+1]; ++a) {
                    int2 edge=edges[a];
                    int value=table[edge.y + chosen[edge.x]*size + t];
                    cost+=contribution(value, blocked, penalty);
                }
                if (noise) cost+=mix(iteration ^ (i*65537u+t)) % (noise+1);
                key = cost*64 + t;
            }
            for (int delta=16; delta>0; delta>>=1) {
                long long k = __shfl_down_sync(0xffffffffu, key, delta);
                if (k<key) key=k;
            }
            if (!(t&31)) halves[t>>5]=key;
            __syncthreads();
            if (!t) chosen[i]=(int)((halves[0]<halves[1] ? halves[0] : halves[1])&63);
            __syncthreads();
        }
    }

    long long sum=0;
    for(int i=t; i<count; i+=64) {
        int k=chosen[i];
        int size=offset[i+1]-offset[i];
        out[sample*count+i]=k;
        int price=unary[offset[i]+k];
        sum+=(price==blocked ? (1LL<<45):price);
        for(int a=start[i];a<start[i+1];++a){
            int2 edge=edges[a];
            if(i<edge.x){
                int p=table[edge.y + chosen[edge.x]*size+k];
                sum+=(p==blocked ? (1LL<<45):p);
            }
        }
    }
    for (int d=16; d>0; d>>=1) sum+=__shfl_down_sync(0xffffffffu,sum,d);
    if (!(t&31)) halves[t>>5]=sum;
    __syncthreads();
    if(!t) scores[sample]=halves[0]+halves[1];
}
