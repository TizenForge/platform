// One call per frame. Return eight (left, width, height, border) tuples.
static int boxes[32];
int *layout(int prev, int next, double t) {
    double u = 1-t, grow = 1-u*u*u;
    int x = 96 - 400*(next>3 ? next-3 : 0);
    for(int i=0;i<8;i++) {
        double f = i==next ? grow : i==prev ? 1-grow : 0;
        int *b = boxes+4*i;
        b[0]=x;
        b[1]=360*(1+.12*f)+.5;
        b[2]=203*(1+.12*f)+.5;
        b[3]=4*f+.5;
        x+=b[1]+40;
    }
    return boxes;
}
