// Positions are the low corners of occupied stencils, in board coordinates.
// A single displaced owner permits an exchange or a longer permutation.
extern "C" __global__ void placements(
    const int width, const int height, const int count,
    const int* cells, const int* tower, const int2* stencil,
    const int4* extent, const int* start, const int4* links,
    const int* net_start, int4* out
) {
    int k=blockIdx.x*blockDim.x+threadIdx.x;
    if(k>=count*width*height) return;
    const int i=k/(width*height);
    const int x=k%width, y=(k/width)%height;
    const int4 shape=extent[i];
    out[k]=make_int4(-2,0,0,0);
    if(x<1 || x+shape.z>=width || y+shape.w>height) return;
    int owner=-1, hits=0;
    for(int j=start[i]; j<start[i+1]; ++j) {
        const int2 d=stencil[j];
        int q=(y+d.y)*width+x+d.x;
        int id=cells[q];
        if(id>=0 && id!=i) {
            if(owner!=-1 && id!=owner) return;
            owner=id;
        }
        hits+=tower[q];
    }
    int dx=x-shape.x, dy=y-shape.y, delta=0;
    for(int j=net_start[i]; j<net_start[i+1]; ++j) {
        const int4 r=links[j];
        delta+=abs(r.x+dx)-abs(r.x);
        if(!r.z) delta+=abs(r.y+dy)-abs(r.y);
    }
    out[k]=make_int4(owner,hits,delta,abs(dx)+abs(dy));
}

// Each block evaluates a bundle of permutations. Source and sink shifts
// are applied together. Fixed external ports may slide along their edge.
extern "C" __global__ void bundles(
    const int count, const int n, const int edge_count,
    const int4* extents, const int4* links, const int* edge_ports,
    const int4* moves, const int2* range, const int* batches,
    const int arity, int4* out
) {
    int c=blockIdx.x;
    if(c>=count) return;
    const int tid=threadIdx.x;
    extern __shared__ int data[];
    int* mx=data;
    int* my=data+n;
    int* changed=data+n*2;
    int* partial=data+n*3;
    for(int i=tid;i<n;i+=blockDim.x) mx[i]=my[i]=changed[i]=0;
    __syncthreads();
    int lost=0, bad=0, length=0, steps=0;
    if(tid<arity) {
        int slot=batches[c*arity+tid];
        if(slot>=0) {
            int2 r=range[slot];
            for(int k=r.x;k<r.y;++k) {
                int4 a=moves[k];
                if(atomicExch(changed+a.x,1)) {bad=1;continue;}
                mx[a.x]=a.y;
                my[a.x]=a.z;
                lost+=a.w;
                steps+=abs(a.y)+abs(a.z);
            }
        }
    }
    __syncthreads();
    for(int k=tid;k<edge_count;k+=blockDim.x) {
        int4 net=links[k];
        int dx=net.z+mx[net.x]-mx[net.y];
        int dy=net.w+my[net.x]-my[net.y];
        length+=abs(dx)-abs(net.z);
        if(!edge_ports[k]) length+=abs(dy)-abs(net.w);
    }
    for(int i=tid;i<n-1;i+=blockDim.x) {
        if(!changed[i]) continue;
        int4 a=extents[i];
        for(int j=0;j<i;++j) {
            if(!changed[j]) continue;
            int4 b=extents[j];
            int dx=a.x+mx[i]-b.x-mx[j], dy=a.y+my[i]-b.y-my[j];
            if(dx<b.z && dx>-a.z && dy<b.w && dy>-a.w) bad=1;
        }
    }
    partial[tid]=bad;
    partial[tid+blockDim.x]=lost;
    partial[tid+2*blockDim.x]=length;
    partial[tid+3*blockDim.x]=steps;
    __syncthreads();
    for(int j=blockDim.x/2;j>0;j/=2) {
        if(tid<j) for(int r=0;r<4;++r) {
            int at=tid+r*blockDim.x;
            partial[at]+=partial[at+j];
        }
        __syncthreads();
    }
    if(!tid) out[c]=make_int4(partial[0],partial[blockDim.x],
        partial[2*blockDim.x],partial[3*blockDim.x]);
}
