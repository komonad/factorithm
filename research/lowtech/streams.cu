// Fixed slot order, variable chain breaks, pickup and drop columns, directions,
// feed phase, and terminal row origin. Test cumulative supply at each tap.
extern "C" __global__ void evaluate(
    const int* patterns, const int count, const int variants,
    const int top_width, const int receivers, const int height,
    unsigned long long* winners, unsigned long long* valid)
{
    const int row=blockIdx.y;
    const int code=blockIdx.x*blockDim.x+threadIdx.x;
    if (row>=count || code>=variants) return;
    const int* p=patterns+row*32;
    int q=code;
    const int dir=q%4; q/=4;
    const int pickup=q%6; q/=6;
    const int drops=q%9; q/=9;
    const int lead=q%13; q/=13;
    const int gap=q%17; q/=17;
    const int split=q;
    if (split>=p[2] || (gap==0 && split)) return;
    const int width=max(top_width,max(p[0]+gap,lead+3*receivers));
    int span=0;
    int worst=0;
    for (int t=0;t<2;t++) {
        const int n=p[3+t];
        const int sign=(dir>>t)&1;
        const int a=pickup/2;
        const int b=pickup%2+(pickup%2>=a);
        const int base=lead+1+(t?b:a);
        const int delta=(t?drops/3:drops%3)-1;
        for (int j=0;j<n;j++) {
            const int k=sign?n-1-j:j;
            const int site=p[5+12*t+2*k]+delta+(p[6+12*t+2*k]>=split?gap:0);
            const int ix=receivers*j/n;
            const int demand=base+3*(sign?receivers-1-ix:ix);
            if ((!sign && site>demand) || (sign && site<demand))return;
            worst=max(worst,abs(site-demand));
            if (!j) span+=1+abs(site-(base+(sign?0:3*(receivers-1))));
        }
    }
    // Width fixes area within this family. Tie breaks include both item
    // trunks, last raw taps, output margins, stations and local overhangs.
    const int raw=p[29]+(p[30]>=split?gap:0)+max(top_width,p[31]+gap);
    const int score=width*height*128+12*(span+raw+width-lead)+7*p[1]+worst;
    const unsigned long long key=((unsigned long long)score<<32)|code;
    atomicMin(winners+4*row+dir,key);
    atomicAdd(valid,1ULL);
}
