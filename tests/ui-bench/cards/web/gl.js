// Retain text in a single canvas atlas. The GPU scales only the rounded boxes.
function renderer(colors) {
    document.body.innerHTML="";
    const canvas=document.createElement("canvas");
    canvas.width=1920;
    canvas.height=1080;
    canvas.style.cssText="position:absolute;left:0;top:0";
    document.body.appendChild(canvas);
    const gl=canvas.getContext("webgl",{alpha:false,antialias:false});
    if(!gl)throw Error("WebGL unavailable");
    const program=gl.createProgram();
    function shader(type,source){
        const s=gl.createShader(type);
        gl.shaderSource(s,source);
        gl.compileShader(s);
        if(!gl.getShaderParameter(s,gl.COMPILE_STATUS))throw Error(gl.getShaderInfoLog(s));
        gl.attachShader(program,s);
    }
    shader(gl.VERTEX_SHADER,`
        attribute vec2 corner;
        uniform vec4 rect;
        varying vec2 uv;
        void main(){
            uv=corner;
            vec2 p=rect.xy+corner*rect.zw;
            gl_Position=vec4(p/vec2(960.,-540.)+vec2(-1.,1.),0.,1.);
        }`);
    shader(gl.FRAGMENT_SHADER,`
        precision highp float;
        varying vec2 uv;
        uniform sampler2D atlas;
        uniform vec4 rect;
        uniform vec3 tint;
        uniform float radius;
        uniform vec2 offset;
        void main(){
            float a;
            if(radius<0.){
                a=texture2D(atlas,(offset+uv*rect.zw)/1024.).a;
            }else{
                vec2 d=abs(uv-.5)*rect.zw-.5*rect.zw+radius;
                a=clamp(radius+.5-length(max(d,0.)),0.,1.);
            }
            gl_FragColor=vec4(tint,a);
        }`);
    gl.linkProgram(program);
    if(!gl.getProgramParameter(program,gl.LINK_STATUS))throw Error(gl.getProgramInfoLog(program));
    gl.useProgram(program);
    gl.bindBuffer(gl.ARRAY_BUFFER,gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER,new Float32Array([0,0,1,0,0,1,1,1]),gl.STATIC_DRAW);
    const corner=gl.getAttribLocation(program,"corner");
    gl.enableVertexAttribArray(corner);
    gl.vertexAttribPointer(corner,2,gl.FLOAT,false,0,0);
    const [rect,tint,radius,offset]=["rect","tint","radius","offset"].map(k=>gl.getUniformLocation(program,k));
    const atlas=document.createElement("canvas");
    atlas.width=atlas.height=1024;
    const ctx=atlas.getContext("2d");
    ctx.textBaseline="middle";
    function label(str,x,y,w,h,size,center=false){
        ctx.font=size+"px sans-serif";
        ctx.textAlign=center?"center":"left";
        ctx.fillText(str,x+(center?w/2:0),y+h/2);
        return (left,top,color=0xffffff)=>box(left,top,w,h,color,-1,x,y);
    }
    const title=label("Web on the TV",0,0,640,80,56);
    const prompt=label("Press down, then OK to type",0,80,900,72,36);
    const last=["","left","right"].map((key,i)=>label("Last key: "+key,320*i,160,320,48,28));
    const cards=colors.map((color,i)=>({
        rgb:parseInt(color,16),
        number:label(i+1,0,224+i*100,100,100,72,true),
        caption:label("Card "+(i+1),110,224+i*100,180,48,28)
    }));
    gl.bindTexture(gl.TEXTURE_2D,gl.createTexture());
    gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MIN_FILTER,gl.LINEAR);
    gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,gl.RGBA,gl.UNSIGNED_BYTE,atlas);
    gl.clearColor(16/255,24/255,32/255,1);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA,gl.ONE_MINUS_SRC_ALPHA);
    function box(x,y,w,h,c,r,u=0,v=0){
        gl.uniform4f(rect,x,y,w,h);
        gl.uniform3f(tint,(c>>16)/255,((c>>8)&255)/255,(c&255)/255);
        gl.uniform1f(radius,r);
        gl.uniform2f(offset,u,v);
        gl.drawArrays(gl.TRIANGLE_STRIP,0,4);
    }
    return (b,key)=>{
        gl.clear(gl.COLOR_BUFFER_BIT);
        title(96,238);
        last[key](96,356,0x9aa4b0);
        box(100,765,952,72,0x1c2a38,10);
        prompt(120,765);
        cards.forEach(({rgb,number,caption},i)=>{
            const j=i*4,x=b[j],w=b[j+1],h=b[j+2],d=b[j+3];
            if(x>=1920||x+w<=0)return;
            if(d)box(x,439,w,h,0xffffff,16);
            box(x+d,439+d,w-2*d,h-2*d,rgb,16-d);
            number(x+w/2-50,439+h/2-50);
            caption(x,451+h,d>=2?0xffffff:0x9aa4b0);
        });
    };
}
