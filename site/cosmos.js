// The journey at the top of the page: universe, galaxy, solar system, planet.
// Plain WebGL2, everything procedural: no textures or libraries to download.
// The Sun sits at the origin and the camera distance shrinks exponentially with
// the scroll, so the whole trip is one continuous zoom through a single world.
(() => {
  "use strict";
  const V = {
    sub: (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]],
    add: (a, b, k = 1) => [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k],
    dot: (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2],
    cross: (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]],
    len: (a) => Math.hypot(...a),
    norm: (a) => { const l = Math.hypot(...a) || 1; return [a[0] / l, a[1] / l, a[2] / l]; },
    mix: (a, b, t) => [0, 1, 2].map((i) => a[i] + (b[i] - a[i]) * t),
  };
  const clamp = (v, a = 0, b = 1) => Math.min(b, Math.max(a, v));
  const smooth = (a, b, v) => { const t = clamp((v - a) / (b - a)); return t * t * (3 - 2 * t); };

  /* ---------- world ---------- */
  const GR = 2000;                    // galaxy radius
  const GC = [-1010, 0, 420];         // galaxy centre, seen from the Sun
  // color a/b: surface; kind 0 rock, 1 banded gas, 2 ice; ring: inner/outer
  const PLANETS = [
    { r: .54, orbit: 3.7, a: .62, spin: 1.1, a1: [.86, .38, .2], a2: [.32, .1, .06], air: [1, .55, .32], kind: 0, ring: [0, 0] },
    { r: .5, orbit: 5.3, a: 4.8, spin: .8, a1: [.75, .86, .84], a2: [.12, .34, .36], air: [.5, .95, .9], kind: 2, ring: [0, 0] },
    { r: .68, orbit: 9.6, a: 2.02, spin: .42, a1: [.84, .72, .95], a2: [.42, .27, .62], air: [.75, .6, 1], kind: 1, ring: [1.45, 2.3] },
    { r: .34, orbit: 6.3, a: 3.14, spin: .2, a1: [.72, .74, .78], a2: [.2, .21, .26], air: [.75, .82, 1], kind: 0, ring: [0, 0] },
    { r: .6, orbit: 13.2, a: 3.85, spin: 1.2, a1: [.55, .85, .5], a2: [.12, .3, .2], air: [.6, 1, .65], kind: 1, ring: [0, 0] },
    { r: .54, orbit: 8.5, a: 3.12, spin: 1.25, a1: [.92, .76, .42], a2: [.38, .25, .09], air: [1, .84, .48], kind: 0, ring: [0, 0] },
  ];

  /* camera keys: scroll, ln(distance), yaw, pitch, lens shift x/y (desktop), x/y (portrait), planet approach */
  const ln = Math.log;
  const KEYS = [
    [0, ln(6100), .5, .62, .36, .06, .12, -.5, 0],
    [.1, ln(5000), .62, .66, .36, .04, .12, -.48, 0],
    [.21, ln(2900), .95, .78, .3, 0, 0, .34, 0],
    [.33, ln(2100), 1.2, .7, .3, 0, 0, .34, 0],
    [.47, ln(27.5), 1.75, .5, .43, 0, 0, .34, 0],
    [.57, ln(26), 1.95, .46, .43, 0, 0, .34, 0],
    [.66, ln(22.5), 2.18, .38, .44, 0, .14, .34, .22],
    [.7, ln(22), 2.24, .37, .44, 0, .14, .34, .22],
    [.77, ln(26), 2.5, .42, .43, 0, 0, .34, 0],
    [.82, ln(25.5), 2.6, .42, .43, 0, 0, .34, 0],
    [.93, ln(1), 2.9, .1, 0, -.8, 0, -.5, 1],
    [1, ln(.94), 2.96, .1, 0, -.92, 0, -.58, 1],
  ];
  const camAt = (p) => {
    let i = 0; while (i < KEYS.length - 2 && p > KEYS[i + 1][0]) i++;
    // monotone cubic: no stops between keys, no overshoot
    const A = KEYS[i], B = KEYS[i + 1], h = B[0] - A[0], t = clamp((p - A[0]) / h);
    const slope = (k, j) => (KEYS[k + 1][j] - KEYS[k][j]) / (KEYS[k + 1][0] - KEYS[k][0]);
    const tan = (k, j) => { if (k === 0 || k === KEYS.length - 1) return 0; const a = slope(k - 1, j), b = slope(k, j); return a * b <= 0 ? 0 : 2 * a * b / (a + b); };
    const t2 = t * t, t3 = t2 * t;
    return A.map((v, j) => j === 0 ? p : (2 * t3 - 3 * t2 + 1) * v + (t3 - 2 * t2 + t) * h * tan(i, j) + (3 * t2 - 2 * t3) * B[j] + (t3 - t2) * h * tan(i + 1, j));
  };

  /* ---------- shaders ---------- */
  const HEAD = "#version 300 es\nprecision highp float;\n";
  const NOISE = `
float h31(vec3 p){p=fract(p*.1031);p+=dot(p,p.zyx+31.32);return fract((p.x+p.y)*p.z);}
float vn(vec3 x){vec3 i=floor(x),f=fract(x);f=f*f*f*(f*(f*6.-15.)+10.);
 return mix(mix(mix(h31(i),h31(i+vec3(1,0,0)),f.x),mix(h31(i+vec3(0,1,0)),h31(i+vec3(1,1,0)),f.x),f.y),
 mix(mix(h31(i+vec3(0,0,1)),h31(i+vec3(1,0,1)),f.x),mix(h31(i+vec3(0,1,1)),h31(i+vec3(1,1,1)),f.x),f.y),f.z);}
float fbm(vec3 p,int n){float a=.5,s=0.;for(int i=0;i<n;i++){s+=a*vn(p);p=p.yzx*2.03+17.1;a*=.5;}return s;}`;
  const CAM = `uniform vec3 R,U,F;uniform vec4 P;/* fx fy sx sy */
vec4 proj(vec3 v){float x=dot(v,R),y=dot(v,U),z=dot(v,F);return vec4(x*P.x+P.z*z,y*P.y+P.w*z,0.,z);}`;
  const TRI = HEAD + `out vec2 uv;void main(){vec2 q=vec2((gl_VertexID<<1)&2,gl_VertexID&2);uv=q;gl_Position=vec4(q*2.-1.,0,1);}`;

  const SRC = {
    // galaxy disc baked once: spiral arms, dust lanes, warm core
    bake: [TRI, HEAD + NOISE + `in vec2 uv;out vec4 o;void main(){vec2 p=(uv-.5)*2.;float r=length(p);float a=atan(p.y,p.x);
 vec2 w=p+.09*(vec2(fbm(vec3(p*4.,1.),5),fbm(vec3(p*4.,9.),5))-.5);float rw=length(w),aw=atan(w.y,w.x);
 float s=aw*2.+log(rw+.03)*6.2;float arm=pow(.5+.5*cos(s),2.4);float arm2=pow(.5+.5*cos(s*2.+1.2),4.)*.35;
 float lane=smoothstep(.45,.95,.5+.5*cos(s+.95))*smoothstep(.06,.22,r);
 float n=fbm(vec3(p*9.,3.),6),n2=fbm(vec3(p*22.,5.),5);
 float disc=exp(-r*2.7)*smoothstep(1.,.62,r);
 float d=disc*(.1+1.35*(arm+arm2)*smoothstep(.22,.75,n)*(.55+n2));
 d*=1.-.8*lane*smoothstep(.3,.65,n);
 float core=exp(-r*r*190.)*1.5+exp(-r*15.)*.62;
 vec3 c=d*mix(vec3(1.,.74,.5),vec3(.42,.58,1.),smoothstep(.08,.5,r));
 float hii=smoothstep(.62,.8,fbm(vec3(p*17.,8.),4))*arm*disc;c+=hii*vec3(1.4,.32,.5);
 c+=core*vec3(1.,.78,.52);o=vec4(c,1);}`],
    // faint nebula behind everything
    neb: [TRI, HEAD + NOISE + `in vec2 uv;out vec4 o;void main(){vec3 p=vec3(uv*vec2(5.,3.2),2.);float w=fbm(p+3.*fbm(p*.7,4),6);
 float m=smoothstep(.42,.85,w);vec3 c=mix(vec3(.05,.12,.3),vec3(.2,.1,.27),fbm(p*.6+8.,3)*1.5-.3)*m;o=vec4(c,1);}`],
    back: [TRI, HEAD + `in vec2 uv;out vec4 o;uniform sampler2D t;uniform vec4 k;uniform float a;void main(){vec2 q=(uv-.5)*k.z*vec2(min(a,1.5)/1.5,min(1.,1.5/a))+.5+k.xy;o=vec4(texture(t,q).rgb*k.w+vec3(.0016,.0022,.0055),1);}`],
    // endless zoom star field; kind>.5 draws small distant galaxies
    star: [HEAD + CAM + `layout(location=0) in vec4 a;layout(location=1) in vec4 b;uniform float L,px,gal,D;out vec3 c;out vec4 v;
void main(){float t=fract(a.w+L*.5);float s=exp2(t*7.-2.);vec3 w=a.xyz*s*D+F*D*0.;vec4 q=proj(w);
 float fade=smoothstep(0.,.25,t)*smoothstep(1.,.82,t);float m=b.x;
 float kind=step(.93,b.y)*gal;float sz=mix(1.1+3.2*m*m*m,mix(9.,46.,m*m),kind);
 c=mix(vec3(.62,.75,1.),vec3(1.,.8,.6),b.z)*fade*mix(.16+1.7*m*m*m*m,.3,kind);v=vec4(kind,b.w*6.283,.18+.7*b.z,b.y*90.);
 gl_Position=q;if(q.w<=0.)gl_Position=vec4(2,2,2,1);gl_PointSize=sz*px;}`,
      HEAD + `in vec3 c;in vec4 v;out vec4 o;void main(){vec2 p=gl_PointCoord*2.-1.;float r=length(p);if(v.x<.5){o=vec4(c*exp(-r*r*4.)*smoothstep(1.,.7,r)*1.6,0);return;}
 float s=sin(v.y),k=cos(v.y);p=mat2(k,s,-s,k)*p;p.y/=v.z;r=length(p);float a=atan(p.y,p.x);
 float arm=.45+.75*pow(.5+.5*cos(a*2.+log(r+.05)*5.+v.w),2.);float d=exp(-r*4.5)*arm+exp(-r*r*70.)*1.6;o=vec4(c*d*smoothstep(1.,.5,r)*2.2,0);}`],
    disc: [HEAD + CAM + `uniform vec3 C;uniform float S;out vec2 uv;void main(){vec2 q=vec2(gl_VertexID&1,gl_VertexID>>1)*2.-1.;uv=q*.5+.5;gl_Position=proj(C+vec3(q.x,0,q.y)*S);}`,
      HEAD + `in vec2 uv;out vec4 o;uniform sampler2D t;uniform float k;void main(){vec3 c=texture(t,uv).rgb;o=vec4(c*k,clamp(k*dot(c,vec3(.12)),0.,.5));}`],
    dust: [HEAD + CAM + `layout(location=0) in vec4 a;layout(location=1) in vec4 b;uniform vec3 C;uniform float S,px,k,near;out vec3 c;
void main(){vec3 w=C+a.xyz*S;vec4 q=proj(w);gl_Position=q;if(q.w<=0.)gl_Position=vec4(2,2,2,1);
 float s=a.w*px*near/max(q.w,1e-3);float m=clamp(s,1.15*px,7.*px);c=b.rgb*k*min(1.,s*s/(m*m)+.12);gl_PointSize=m;}`,
      HEAD + `in vec3 c;out vec4 o;void main(){vec2 p=gl_PointCoord*2.-1.;float r=dot(p,p);o=vec4(c*exp(-r*3.5)*smoothstep(1.,.6,r),0);}`],
    trail: [HEAD + CAM + `uniform vec3 C;uniform vec4 T;/* radius angle width len */uniform float px;out vec2 v;void main(){float i=float(gl_VertexID>>1)/220.,s=float(gl_VertexID&1)*2.-1.;
 float an=T.y-i*6.2832;vec3 d=vec3(cos(an),0,sin(an));vec3 w=C+d*T.x;float z=max(dot(w,F),.05);w+=d*s*T.z*z;v=vec2(i,s);gl_Position=proj(w);}`,
      HEAD + `in vec2 v;out vec4 o;uniform vec4 K;void main(){float e=exp(-v.y*v.y*5.);float a=pow(max(0.,1.-v.x*1.7),2.6)*.85+.05;o=vec4(K.rgb*e*a*K.w,0);}`],
    sun: [TRI, HEAD + NOISE + `in vec2 uv;out vec4 o;uniform vec3 R,U,F,C;uniform vec4 P;uniform float T,rad,gain;uniform vec2 px;void main(){vec2 n=uv*2.-1.;
 vec3 d=normalize(F+R*(n.x-P.z)/P.x+U*(n.y-P.w)/P.y);float b=dot(C,d);if(b<=0.)discard;float D=length(C);float m2=dot(C,C)-b*b,m=sqrt(max(m2,0.));
 float q=m/rad;vec3 c=vec3(0);float al=0.;
 float pix=D*px.x;float aa=clamp((rad-m)/pix+.5,0.,1.);
 if(aa>0.&&rad>pix*2.){vec3 h=d*(b-sqrt(max(rad*rad-m2,0.)))-C;vec3 s=h/rad;float mu=sqrt(max(0.,1.-q*q));
  float g=fbm(s*5.+vec3(0,T*.05,0),5),g2=fbm(s*16.+T*.04,4);vec3 k=mix(vec3(.75,.13,.015),vec3(2.3,.95,.26),smoothstep(.3,.72,g*.6+g2*.4));c=k*(.35+.8*mu)*aa;al=aa;}
 float e=max(q-1.,0.);vec3 dir=normalize(d*b-C+1e-5);float ray=.72+.56*fbm(dir*3.2+T*.02,4);
 float cor=.62*exp(-e*4.2)*ray+.05/(1.+e*e*1.3)+.006/(1.+e*.35);c+=(1.-al)*cor*vec3(1.5,.7,.3)*smoothstep(34.,6.,q);
 float pt=exp(-(m*m)/(pix*pix*5.));c+=pt*vec3(1.4,1.2,1.)*gain;o=vec4(c*min(1.,gain*2.),al);}`],
    planet: [TRI, HEAD + NOISE + `in vec2 uv;out vec4 o;uniform vec3 R,U,F,C,W,A,B,Air,N;uniform vec4 P;uniform float T,rad,kind,alert;uniform vec2 px,ring;uniform vec3 AC;
void main(){vec2 n=uv*2.-1.;vec3 d=normalize(F+R*(n.x-P.z)/P.x+U*(n.y-P.w)/P.y);float b=dot(C,d);float D=length(C);float m2=dot(C,C)-b*b,m=sqrt(max(m2,0.)),pix=max(D-rad*.9,.05)*px.x;
 vec3 Ls=normalize(-W);vec3 c=vec3(0);float al=0.;float cov=b>0.?clamp((rad-m)/pix+.5,0.,1.):0.;float tp=1e9;
 if(cov>0.){float t=b-sqrt(max(rad*rad-m2,0.));tp=t;vec3 s=normalize(d*t-C);float near=smoothstep(3.5,1.5,D/rad);
  vec3 q=vec3(s.x*cos(T)+s.z*sin(T),s.y,s.z*cos(T)-s.x*sin(T));vec3 k;float spec=0.;vec3 nn=s;
  if(kind<.5){float h=fbm(q*2.6+4.,7),h2=fbm(q*9.+h*2.,6);k=mix(B,A,smoothstep(.34,.66,h));k=mix(k,A*1.25+vec3(.12),smoothstep(.56,.76,h2)*.6);k*=.62+.75*h2;
   float e=.02;vec3 gr=vec3(fbm(q*9.+h*2.+vec3(e*9.,0,0),5),fbm(q*9.+h*2.+vec3(0,e*9.,0),5),fbm(q*9.+h*2.+vec3(0,0,e*9.),5))-fbm(q*9.+h*2.,5);nn=normalize(s-gr*1.1);}
  else if(kind<1.5){float w=fbm(vec3(q.x*3.,q.y*9.,q.z*3.),5);float bd=fbm(vec3(2.,q.y*7.+w*.9,1.),4);float st=fbm(vec3(q.x*4.,q.y*26.+w*3.,q.z*4.),5);k=mix(B,A,smoothstep(.28,.7,bd*.7+st*.3));k*=.75+.5*st;}
  else{float h=fbm(q*3.+1.,6);float cl=fbm(q*vec3(4.,7.,4.)+fbm(q*3.,4)*2.,6);k=mix(B*.7,B*1.5,h);spec=.5;float cc=smoothstep(.46,.68,cl);k=mix(k,A,cc);spec*=1.-cc;}
  float nl=dot(nn,Ls),sl=dot(s,Ls);float day=max(nl,0.)*smoothstep(-.12,.2,sl);float mu=max(dot(s,-d),0.);
  c=k*k*(day*3.1+.012);vec3 hv=normalize(Ls-d);c+=spec*pow(max(dot(s,hv),0.),40.)*vec3(1.,.9,.75)*day*2.;
  float fr=pow(1.-mu,3.2);c+=Air*fr*smoothstep(-.35,.5,sl)*1.35;c=mix(c,c+Air*.1*smoothstep(-.2,.6,sl),.7);
  if(kind<.5){float v=fbm(q*7.+3.,4);float ci=smoothstep(.55,.72,v)*smoothstep(.55,.9,vn(q*330.))*smoothstep(.42,.7,vn(q*80.));c+=ci*vec3(.6,.3,.11)*smoothstep(.05,-.2,sl)*.9*near*mu;}
  if(ring.y>0.){float tt=dot(-s*rad,N)/dot(Ls,N);if(tt>0.){float rr=length(s*rad+Ls*tt)/rad;c*=1.-.6*smoothstep(ring.x,ring.x+.1,rr)*smoothstep(ring.y,ring.y-.1,rr);}}
  al=cov;c*=cov;}
 if(b>0.){float e=max(m-rad,0.)/rad;vec3 g=normalize(d*b-C);float lit=smoothstep(-.45,.75,dot(g,Ls));float back=pow(max(dot(d,Ls),0.),6.);
  float at=exp(-e*26.)*.9+exp(-e*7.)*.13;c+=(1.-cov)*Air*at*(lit*(.85+1.6*back));
  if(alert>0.){float q=m/rad;float w=exp(-pow((q-1.55)*22.,2.))*.7+exp(-max(q-1.,0.)*3.4)*.4;c+=(1.-cov)*AC*w*alert;}}
 if(ring.y>0.){float t=dot(C,N)/dot(d,N);if(t>0.){vec3 h=d*t-C;float q=length(h)/rad;if(q>ring.x&&q<ring.y){float x=(q-ring.x)/(ring.y-ring.x);
  float de=(.35+.65*fbm(vec3(q*26.,1.,2.),4))*smoothstep(0.,.08,x)*smoothstep(1.,.85,x)*(1.-.85*smoothstep(.03,.0,abs(x-.62)));
  float bl=dot(-h,Ls);float sh=length(h+Ls*bl);float sd=bl<0.?1.:mix(.24,1.,smoothstep(.72,1.12,sh/rad));
  float a=de*.72;if(t>tp)a*=1.-cov;vec3 rc=mix(A*A,vec3(.8,.62,.5),.45)*(.62*(.55+.9*de)*sd+.012);c=mix(c,rc*a+c*(1.-a),1.);al=al+a*(1.-al);}}}
 o=vec4(c,al);}`],
    down: [TRI, HEAD + `in vec2 uv;out vec4 o;uniform sampler2D t;uniform vec2 px;uniform float first;void main(){vec3 c=texture(t,uv).rgb*4.;c+=texture(t,uv+px).rgb+texture(t,uv-px).rgb+texture(t,uv+vec2(px.x,-px.y)).rgb+texture(t,uv+vec2(-px.x,px.y)).rgb;c/=8.;
 if(first>.5){c=min(c,vec3(12.));float l=max(c.r,max(c.g,c.b));c*=smoothstep(.35,1.4,l);}o=vec4(c,1);}`],
    up: [TRI, HEAD + `in vec2 uv;out vec4 o;uniform sampler2D t;uniform vec2 px;void main(){vec3 c=vec3(0);c+=texture(t,uv+vec2(-px.x*2.,0)).rgb+texture(t,uv+vec2(px.x*2.,0)).rgb+texture(t,uv+vec2(0,px.y*2.)).rgb+texture(t,uv+vec2(0,-px.y*2.)).rgb;
 c+=2.*(texture(t,uv+px).rgb+texture(t,uv-px).rgb+texture(t,uv+vec2(px.x,-px.y)).rgb+texture(t,uv+vec2(-px.x,px.y)).rgb);o=vec4(c/12.,1);}`],
    out: [TRI, HEAD + `in vec2 uv;out vec4 o;uniform sampler2D t,b;uniform float T;void main(){vec3 c=texture(t,uv).rgb+texture(b,uv).rgb*.2;
 vec2 q=uv-.5;c*=1.-dot(q,q)*.55;c=(c*(2.51*c+.03))/(c*(2.43*c+.59)+.14);c=pow(clamp(c,0.,1.),vec3(1./2.2));
 vec3 g=fract(vec3(gl_FragCoord.xyx)*.1031+T);g+=dot(g,g.yzx+33.33);c+=(fract((g.x+g.y)*g.z)-.5)*.014;o=vec4(c,1);}`],
  };

  window.OrbitCosmos = (canvas) => {
    const gl = canvas.getContext("webgl2", { alpha: false, antialias: false, depth: false, stencil: false, powerPreference: "high-performance" });
    if (!gl) return null;
    const hdr = !!gl.getExtension("EXT_color_buffer_float") || !!gl.getExtension("EXT_color_buffer_half_float");
    const prog = {};
    for (const [name, src] of Object.entries(SRC)) {
      const p = gl.createProgram();
      src.forEach((s, i) => { const o = gl.createShader(i ? gl.FRAGMENT_SHADER : gl.VERTEX_SHADER); gl.shaderSource(o, s); gl.compileShader(o); gl.attachShader(p, o); });
      gl.linkProgram(p); prog[name] = { p, u: {} };
    }
    for (const [name, o] of Object.entries(prog)) {
      if (!gl.getProgramParameter(o.p, gl.LINK_STATUS)) {
        if (!gl.isContextLost()) console.warn("Orbit scene:", name, gl.getAttachedShaders(o.p).map((s) => gl.getShaderInfoLog(s)).join(" "));
        return null;
      }
      const n = gl.getProgramParameter(o.p, gl.ACTIVE_UNIFORMS);
      for (let i = 0; i < n; i++) { const a = gl.getActiveUniform(o.p, i); o.u[a.name] = [gl.getUniformLocation(o.p, a.name), a.type]; }
    }
    const use = (name, vals) => {
      const o = prog[name]; gl.useProgram(o.p);
      for (const k in vals) {
        const u = o.u[k]; if (!u) continue; const v = vals[k];
        if (u[1] === gl.FLOAT) gl.uniform1f(u[0], v);
        else if (u[1] === gl.FLOAT_VEC2) gl.uniform2fv(u[0], v);
        else if (u[1] === gl.FLOAT_VEC3) gl.uniform3fv(u[0], v);
        else if (u[1] === gl.FLOAT_VEC4) gl.uniform4fv(u[0], v);
        else gl.uniform1i(u[0], v);
      }
    };
    const target = (w, h, half) => {
      const t = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, t);
      if (half) gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16F, w, h, 0, gl.RGBA, gl.HALF_FLOAT, null);
      else gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
      for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, v);
      const f = gl.createFramebuffer(); gl.bindFramebuffer(gl.FRAMEBUFFER, f);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, t, 0);
      return { t, f, w, h };
    };
    const into = (o) => { gl.bindFramebuffer(gl.FRAMEBUFFER, o ? o.f : null); gl.viewport(0, 0, o ? o.w : canvas.width, o ? o.h : canvas.height); };
    const tex = (o, unit = 0) => { gl.activeTexture(gl.TEXTURE0 + unit); gl.bindTexture(gl.TEXTURE_2D, o.t); };
    const empty = gl.createVertexArray();
    const full = () => { gl.bindVertexArray(empty); gl.drawArrays(gl.TRIANGLES, 0, 3); };

    /* seeded random: the same sky for everyone */
    let seed = 20261225;
    const rnd = () => { seed = (seed + 0x6D2B79F5) | 0; let t = Math.imul(seed ^ (seed >>> 15), 1 | seed); t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t; return ((t ^ (t >>> 14)) >>> 0) / 4294967296; };
    const gauss = () => Math.sqrt(-2 * Math.log(rnd() + 1e-9)) * Math.cos(6.2832 * rnd());
    const cloud = (n, fill) => {
      const d = new Float32Array(n * 8); for (let i = 0; i < n; i++) d.set(fill(i), i * 8);
      const vao = gl.createVertexArray(); gl.bindVertexArray(vao);
      gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer()); gl.bufferData(gl.ARRAY_BUFFER, d, gl.STATIC_DRAW);
      for (const i of [0, 1]) { gl.enableVertexAttribArray(i); gl.vertexAttribPointer(i, 4, gl.FLOAT, false, 32, i * 16); }
      return { vao, n };
    };
    const small = Math.min(innerWidth, innerHeight) < 700;
    const stars = cloud(small ? 3200 : 5200, () => { const z = rnd() * 2 - 1, a = rnd() * 6.2832, s = Math.sqrt(1 - z * z); return [s * Math.cos(a), z, s * Math.sin(a), rnd(), rnd(), rnd(), rnd(), rnd()]; });
    const dust = cloud(small ? 26000 : 60000, () => {
      const bulge = rnd() < .14;
      let r = bulge ? Math.abs(gauss()) * .075 : Math.min(.98, .05 - Math.log(1 - rnd() * .97) * .27);
      const arm = rnd() < .5 ? 0 : Math.PI, off = gauss() * (.24 + .1 * rnd()) + (rnd() < .22 ? rnd() * 6.28 : 0);
      const a = bulge ? rnd() * 6.2832 : arm - Math.log(r + .03) * 3.1 + off;
      const y = gauss() * (bulge ? .035 : .008 + .006 * (1 - r));
      const warm = clamp(1.15 - r * 3.2 + gauss() * .15), hii = !bulge && rnd() < .035, l = .3 + 1.5 * Math.pow(rnd(), 5);
      const c = hii ? [1.5, .4, .62] : V.mix([.5, .68, 1.2], [1.2, .82, .52], warm);
      return [r * Math.cos(a), y, r * Math.sin(a), .55 + 1.6 * Math.pow(rnd(), 7) + (hii ? 1 : 0), c[0] * l, c[1] * l, c[2] * l, 0];
    });
    // belt of rocks and dust between the planets
    const belt = cloud(small ? 3500 : 8000, () => {
      const r = 11.7 + gauss() * .75, a = rnd() * 6.2832, l = .1 + .5 * Math.pow(rnd(), 4);
      return [r * Math.cos(a), gauss() * .14, r * Math.sin(a), .6 + rnd(), .95 * l, .78 * l, .66 * l, 0];
    });

    const discTex = target(small ? 1024 : 1536, small ? 1024 : 1536, hdr), nebTex = target(768, 512, hdr);
    gl.disable(gl.BLEND);
    into(discTex); use("bake", {}); full();
    into(nebTex); use("neb", {}); full();

    let W = 0, H = 0, scene, mips = [];
    const free = (o) => { gl.deleteTexture(o.t); gl.deleteFramebuffer(o.f); };
    const api = { quality: 1, labels: [] };
    api.resize = () => {
      const w = canvas.clientWidth, h = canvas.clientHeight; if (!w || !h) return;
      const cap = Math.sqrt((small ? 1.1e6 : 2.6e6) * api.quality / (w * h));
      const d = Math.min(devicePixelRatio || 1, 2, cap);
      const nw = Math.max(2, Math.round(w * d)), nh = Math.max(2, Math.round(h * d));
      if (nw === W && nh === H) return;
      W = canvas.width = nw; H = canvas.height = nh;
      if (scene) [scene, ...mips].forEach(free);
      scene = target(W, H, hdr); mips = [];
      for (let i = 1, a = W, b = H; i < 7; i++) { a = Math.max(2, a >> 1); b = Math.max(2, b >> 1); mips.push(target(a, b, hdr)); }
    };

    api.draw = (p, time, states) => {
      if (!W) api.resize(); if (!W || gl.isContextLost()) return;
      const asp = W / H, tall = asp < .95, k = camAt(clamp(p));
      const f = tall ? 1.72 : 2.25, px = H / 900 * (tall ? 1.05 : 1);
      const sway = Math.sin(time * .11) * .02;
      const D = Math.exp(k[1]) * (tall && p < .9 ? 1.76 : 1) * (tall && p > .9 ? 1.1 : 1), yaw = k[2] + sway, pitch = k[3] + Math.sin(time * .083) * .008;
      const near = k[8];
      const pos = PLANETS.map((q) => { const a = q.a + p * q.spin * 1.6 + time * .004 * q.spin; return [q.orbit * Math.cos(a), 0, q.orbit * Math.sin(a)]; });
      const hero = pos[0];
      // look at the galaxy centre from afar, then at the Sun, then at the first planet
      const w = 1 / (1 + (700 / D) ** 3);
      let look = V.mix(GC.map((v) => v * w), hero, near);
      let dir = [Math.cos(pitch) * Math.cos(yaw), Math.sin(pitch), Math.cos(pitch) * Math.sin(yaw)];
      if (near > 0) { // come round behind the planet, with the Sun rising over its edge
        const n = V.norm(hero), side = [-n[2], 0, n[0]];
        const land = V.norm(V.add(V.add(n, side, .2), [0, 1, 0], .7));
        const visit = V.norm(V.add(V.add(V.mix([0, 0, 0], n, .25), side, 1), [0, 1, 0], .38));
        dir = V.norm(V.mix(dir, V.mix(visit, land, smooth(.8, .94, p)), smooth(0, .72, near)));
      }
      const cam = V.add(look, dir, D);
      const F = V.norm(V.sub(look, cam)), R = V.norm(V.cross(F, [0, 1, 0])), U = V.cross(R, F);
      const P = [f / asp, f, tall ? k[6] : k[4] * smooth(.95, 1.5, asp), tall ? k[7] : k[5]];
      const base = { R, U, F, P }, origin = V.sub([0, 0, 0], cam);
      const L = -Math.log2(D);

      gl.disable(gl.BLEND); into(scene);
      tex(nebTex); use("back", { t: 0, a: asp, k: [yaw * .05, pitch * .06, .62 + .22 * smooth(0, 9, k[1]), .15], }); full();
      gl.enable(gl.BLEND); gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);

      use("star", { ...base, L: L / 3.5, px, D, gal: smooth(6.4, 7.6, k[1]) });
      gl.bindVertexArray(stars.vao); gl.drawArrays(gl.POINTS, 0, stars.n);

      const C = V.add(GC, cam, -1), haze = smooth(ln(170), ln(1700), ln(D));
      if (haze > .002) {
        tex(discTex); gl.bindVertexArray(empty);
        use("disc", { ...base, C, S: GR, t: 0, k: haze * 1.15 }); gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
      }
      const gk = smooth(ln(14), ln(260), ln(D));
      if (gk > .002) {
        use("dust", { ...base, C, S: GR, px, k: gk * .62, near: 3600 });
        gl.bindVertexArray(dust.vao); gl.drawArrays(gl.POINTS, 0, dust.n);
      }

      const sys = smooth(420, 45, D);
      if (sys > .002) {
        use("dust", { ...base, C: origin, S: 1, px, k: sys * .8 * (1 - smooth(.8, 1, near)), near: 34 });
        gl.bindVertexArray(belt.vao); gl.drawArrays(gl.POINTS, 0, belt.n);
        const tk = sys * (1 - smooth(.72, .92, near));
        if (tk > .002) {
          gl.bindVertexArray(empty);
          PLANETS.forEach((q, i) => {
            const a = Math.atan2(pos[i][2], pos[i][0]);
            use("trail", { ...base, C: origin, T: [q.orbit, a, 2.1 / (f * H) * px * 1.6, 1], K: [...q.air, tk * .6] });
            gl.drawArrays(gl.TRIANGLE_STRIP, 0, 442);
          });
        }
      }
      // a rectangle around the body: a planet costs only the pixels it covers
      const toScreen = (v) => { const z = V.dot(v, F); return [(V.dot(v, R) * P[0] / z + P[2]) * .5 + .5, (V.dot(v, U) * P[1] / z + P[3]) * .5 + .5, z]; };
      const box = (v, r) => {
        const d = V.len(v); if (d < r * 2.2) { gl.disable(gl.SCISSOR_TEST); return true; }
        const [x, y, z] = toScreen(v); if (z <= 0) return false;
        const e = r / Math.sqrt(d * d - r * r) * f * H * .5 * 1.25 + 4;
        const x0 = Math.max(0, x * W - e), y0 = Math.max(0, y * H - e), x1 = Math.min(W, x * W + e), y1 = Math.min(H, y * H + e);
        if (x1 <= x0 || y1 <= y0) return false;
        gl.enable(gl.SCISSOR_TEST); gl.scissor(x0 | 0, y0 | 0, Math.ceil(x1 - x0), Math.ceil(y1 - y0)); return true;
      };
      const pxs = [2 / (f * H), 0];
      const bodies = [{ sun: true, d: V.len(origin) }, ...pos.map((q, i) => ({ i, d: V.len(V.sub(q, cam)) }))].sort((a, b) => b.d - a.d);
      const N = V.norm([.34, 1, .22]);
      for (const b of bodies) {
        if (b.sun) {
          const gain = smooth(2600, 260, D), dusk = smooth(.74, 1, near);
          if (gain > .002 && box(origin, 34 * 1.05)) { use("sun", { ...base, C: origin, T: time, rad: 1.05 - .55 * dusk, gain: gain * (1 - .35 * dusk), px: pxs }); full(); }
        } else if (sys > .01) {
          const q = PLANETS[b.i], c = V.sub(pos[b.i], cam), st = states[b.i];
          if (box(c, q.r * (q.ring[1] ? 2.4 : st.alert > 0 ? 3.4 : 1.7))) {
            use("planet", { ...base, C: c, W: pos[b.i], A: q.a1, B: q.a2, Air: q.air, N, T: time * .02 + b.i + p * 2, rad: q.r * (b.i ? 1 - .97 * smooth(.6, .97, near) : 1), kind: q.kind, ring: q.ring, px: pxs, alert: st.alert * (1 - smooth(.8, .95, near)), AC: st.color }); full();
          }
        }
      }
      gl.disable(gl.SCISSOR_TEST);
      api.labels = pos.map((q, i) => {
        const c = V.sub(q, cam), [x, y, z] = toScreen(c);
        // hidden while the planet is behind the Sun
        const d = V.norm(c), b = V.dot(origin, d), behind = b > 0 && b < V.len(c) && V.len(V.sub(origin, d.map((v) => v * b))) < 1.2;
        return { x, y: 1 - y, r: PLANETS[i].r * (PLANETS[i].ring[1] ? 1.9 : 1) / Math.max(z, .01) * f * .5, far: V.len(c) > V.len(origin) + 1, on: z > 0 && !behind ? smooth(.9, 1, sys) : 0 };
      });

      gl.disable(gl.BLEND);
      let from = scene;
      mips.forEach((m, i) => { into(m); tex(from); use("down", { t: 0, px: [1 / from.w, 1 / from.h], first: i ? 0 : 1 }); full(); from = m; });
      gl.enable(gl.BLEND); gl.blendFunc(gl.ONE, gl.ONE);
      for (let i = mips.length - 1; i > 0; i--) { into(mips[i - 1]); tex(mips[i]); use("up", { t: 0, px: [.5 / mips[i].w, .5 / mips[i].h] }); full(); }
      gl.disable(gl.BLEND);
      into(null); tex(scene); tex(mips[0], 1); use("out", { t: 0, b: 1, T: (time * 7) % 1 }); full();
      gl.activeTexture(gl.TEXTURE0);
    };
    return api;
  };
})();
