function E(t){let e=2216829733,n=3421674724;for(let r=0;r<t.length;r++){e=(e^t[r])>>>0;let i=(e&65535)*435,o=(e>>>16)*435+(i>>>16);n=Math.imul(n,435)+(e<<8)+(o>>>16)>>>0,e=((o&65535)<<16|i&65535)>>>0}return n.toString(16).padStart(8,"0")+e.toString(16).padStart(8,"0")}var G=[[48,0,5791108,"b.fab"],[46,1,2550271,"b.crtyd","b.courtyard"],[34,2,49858,"b.paste"],[36,3,15250087,"b.silks","b.silkscreen"],[38,4,196590,"b.mask"],[31,5,5078980,"b.cu"],[6,6,8361568,"in6.cu"],[5,7,14181631,"in5.cu"],[4,8,5887065,"in4.cu"],[3,9,49858,"in3.cu"],[2,10,12714178,"in2.cu"],[1,11,12763648,"in1.cu"],[0,12,13120564,"f.cu"],[-1,13,14198848,"*.cu"],[39,14,14181631,"f.mask"],[35,15,11837594,"f.paste"],[37,16,15920545,"f.silks","f.silkscreen"],[47,17,16721634,"f.crtyd","f.courtyard"],[49,18,11513775,"f.fab"],[40,19,12763842,"dwgs.user","user.drawings"],[41,20,4882372,"cmts.user","user.comments"],[45,21,16721634,"margin"],[44,22,13685453,"edge.cuts"],[1001,23,14737632,"via"],[1000,24,1118481,"hole"],[42,25,5096554,"eco1.user","user.eco1"],[43,26,12890189,"eco2.user","user.eco2"],[32,27,5791108,"b.adhes","b.adhesive"],[33,28,11513775,"f.adhes","f.adhesive"]],R=new Map;for(let[t,e,n,...r]of G){if(t>=0)R.set(t,[e,n]);for(let i of r)R.set(i,[e,n])}function C(t,e="",n=import.meta.url){let r=t.replace(/^\/+/,""),i=e?`#${e}`:"";if(n.startsWith("http://")||n.startsWith("https://"))return new URL(r,n).pathname+i;return["","assets",r].join("/")+i}function I(t){switch(t){case"top":return{yaw:0,pitch:Math.PI*0.499};case"bottom":return{yaw:0,pitch:-Math.PI*0.499};case"front":return{yaw:0,pitch:0};case"right":return{yaw:Math.PI*0.5,pitch:0};case"back":return{yaw:Math.PI,pitch:0};case"left":return{yaw:-Math.PI*0.5,pitch:0};case"iso":case"fit":default:return{yaw:0.6,pitch:0.7}}}function V(t,e,n){let r=1/0;for(let i=0;i+8<t.length;i+=9){let o=t[i],s=t[i+1],a=t[i+2],h=t[i+3]-o,c=t[i+4]-s,l=t[i+5]-a,d=t[i+6]-o,b=t[i+7]-s,f=t[i+8]-a,v=n[1]*f-n[2]*b,S=n[2]*d-n[0]*f,m=n[0]*b-n[1]*d,x=h*v+c*S+l*m;if(Math.abs(x)<0.000000000001)continue;let u=e[0]-o,y=e[1]-s,P=e[2]-a,T=(u*v+y*S+P*m)/x;if(T<0||T>1)continue;let M=y*l-P*c,w=P*h-u*l,k=u*c-y*h,g=(n[0]*M+n[1]*w+n[2]*k)/x;if(g<0||T+g>1)continue;let D=(d*M+b*w+f*k)/x;if(D>0&&D<r)r=D}return r<1/0?r:null}var L=35*Math.PI/180,q=0.35,z=300,H=`#version 300 es
precision highp float;
out vec2 vUv;
void main() {
  float x = (gl_VertexID & 1) == 0 ? -1.0 : 1.0;
  float y = (gl_VertexID & 2) == 0 ? -1.0 : 1.0;
  vUv = vec2(x * 0.5 + 0.5, 1.0 - (y * 0.5 + 0.5));
  gl_Position = vec4(x, y, 0.0, 1.0);
}
`,O=`#version 300 es
precision highp float;
in vec2 vUv;
uniform vec3 uBgTop;
uniform vec3 uBgBot;
out vec4 outColor;

vec3 linearToSrgb(vec3 c) {
  vec3 lo = c * 12.92;
  vec3 hi = 1.055 * pow(max(c, vec3(0.0)), vec3(1.0 / 2.4)) - 0.055;
  return mix(lo, hi, step(vec3(0.0031308), c));
}

void main() {
  vec3 lin = mix(uBgTop, uBgBot, clamp(vUv.y, 0.0, 1.0));
  outColor = vec4(linearToSrgb(clamp(lin, 0.0, 1.0)), 1.0);
}
`,K=`#version 300 es
precision highp float;
layout(location = 0) in vec3 aPos;
layout(location = 1) in vec3 aNrm;
layout(location = 2) in vec4 aCol;

uniform mat4 uMvp;

out vec3 vPos;
out vec3 vNrm;
out vec4 vCol;
out vec3 vBary;

void main() {
  vPos = aPos;
  vNrm = aNrm;
  vCol = aCol;
  int vid = gl_VertexID % 3;
  vBary = vid == 0 ? vec3(1.0, 0.0, 0.0) : (vid == 1 ? vec3(0.0, 1.0, 0.0) : vec3(0.0, 0.0, 1.0));
  gl_Position = uMvp * vec4(aPos, 1.0);
}
`,j=`#version 300 es
precision highp float;
in vec3 vPos;
in vec3 vNrm;
in vec4 vCol;
in vec3 vBary;

uniform vec3 uEye;
uniform vec3 uRight;
uniform vec3 uUp;
uniform vec3 uFwd;
uniform float uFade;
uniform int uWireMode;
uniform int uShadeMode;

out vec4 outColor;

const float PI = 3.14159265;

vec3 linearToSrgb(vec3 c) {
  vec3 lo = c * 12.92;
  vec3 hi = 1.055 * pow(max(c, vec3(0.0)), vec3(1.0 / 2.4)) - 0.055;
  return mix(lo, hi, step(vec3(0.0031308), c));
}

vec3 estimate(vec3 c) {
  float hi = max(c.r, max(c.g, c.b));
  float lo = min(c.r, min(c.g, c.b));
  if (hi < 0.12 && hi - lo < max(0.015, hi * 0.45)) return vec3(0.52, 0.0, 0.18);
  if (lo > 0.85) return vec3(0.72, 0.0, 0.06);
  if (c.r > 0.18 && c.g > c.r * 0.50 && c.g < c.r * 1.02 && c.b < c.g * 0.50) return vec3(0.16, 0.96, 0.0);
  if (c.r > 0.22 && c.g > c.r * 0.22 && c.g <= c.r * 0.50 && c.b < c.g * 0.50) return vec3(0.20, 0.94, 0.0);
  if (hi - lo < hi * 0.16 && lo > 0.18 && hi < 0.9) return vec3(0.22, 0.90, 0.0);
  if (c.r > c.b * 1.25 && c.g > c.b * 1.12 && c.r > 0.06) return vec3(0.76, 0.0, 0.0);
  if (hi - lo > max(0.015, hi * 0.28)) return vec3(0.32, 0.0, 0.45);
  return vec3(0.55, 0.0, 0.0);
}

vec3 fresnel(vec3 f0, float h) {
  return f0 + (vec3(1.0) - f0) * pow(1.0 - h, 5.0);
}

vec3 lit(vec3 N, vec3 V, vec3 L, vec3 base, vec3 f0, float rough, float metal) {
  vec3 H = normalize(V + L);
  float nl = max(dot(N, L), 0.0);
  float nv = max(dot(N, V), 0.001);
  float nh = max(dot(N, H), 0.0);
  float a = rough * rough;
  float a2 = a * a;
  float d = nh * nh * (a2 - 1.0) + 1.0;
  float D = a2 / max(PI * d * d, 0.0001);
  float k = (rough + 1.0) * (rough + 1.0) / 8.0;
  float G = (nl / (nl * (1.0 - k) + k)) * (nv / (nv * (1.0 - k) + k));
  vec3 F = fresnel(f0, max(dot(V, H), 0.0));
  return (base * (1.0 - metal) * (vec3(1.0) - F) / PI + F * D * G / max(4.0 * nl * nv, 0.001)) * nl;
}

vec3 studio(vec3 R, float rough, float metal) {
  vec3 q = vec3(dot(R, uRight), dot(R, uUp), -dot(R, uFwd));
  float power = mix(180.0, 4.0, rough * rough);
  float strip = smoothstep(0.08, 0.36 + rough * 0.25, q.y) * smoothstep(0.92, 0.58 - rough * 0.18, q.y) * smoothstep(-0.75, -0.15, q.x) * smoothstep(0.85, 0.25, q.x);
  float key = pow(max(dot(q, normalize(vec3(-0.42, 0.68, 0.60))), 0.0), power);
  float fill = pow(max(dot(q, normalize(vec3(0.82, 0.28, 0.50))), 0.0), power * 0.55);
  float lower = pow(max(dot(q, normalize(vec3(0.0, -0.78, 0.62))), 0.0), mix(18.0, 2.5, rough)) * 0.42;
  float face = pow(max(q.z, 0.0), mix(12.0, 2.0, rough)) * 0.52;
  float baffle = 0.08 + 0.14 * smoothstep(-0.55, 0.10, q.y) + 0.52 * strip + 0.45 * smoothstep(0.65, 0.92, q.y);
  return vec3(baffle * mix(0.22, 1.0, metal)) + vec3(1.75, 1.68, 1.56) * key + vec3(0.72, 0.82, 0.96) * fill + vec3(0.55, 0.58, 0.62) * lower + vec3(0.86, 0.83, 0.78) * face * mix(0.16, 1.0, metal);
}

void main() {
  vec3 base = vCol.rgb;
  float alpha = vCol.a;
  vec3 m = estimate(base);
  // Translucent non-silk/FR4 layer (soldermask): glossy LPI epoxy coat matching solid.wgsl / raster.rs
  if (alpha < 0.999 && m.x < 0.74) {
    m = vec3(0.26, 0.0, 1.0);
  }
  float rough = m.x;
  float metal = m.y;
  float coat = m.z;

  vec3 V = normalize(uEye - vPos);
  vec3 N = normalize(vNrm);
  if (dot(N, V) < 0.0) N = -N;
  float nv = max(dot(N, V), 0.0);

  vec3 keyDir = normalize(-uRight * 0.55 + uUp * 0.75 - uFwd * 0.65);
  vec3 fillDir = normalize(uRight * 0.85 + uUp * 0.25 - uFwd * 0.35);
  vec3 rimDir = normalize(-uRight * 0.35 - uUp * 0.45 + uFwd * 0.82);

  vec3 rgb;
  if (uShadeMode == 2) {
    // Diagnostic world-normal shading
    rgb = N * 0.5 + vec3(0.5);
  } else if (uShadeMode == 1) {
    // Matte CAD clay shading for geometry & curvature inspection
    vec3 clay = vec3(0.62, 0.65, 0.70);
    float keyN = max(dot(N, keyDir), 0.0);
    float fillN = max(dot(N, fillDir), 0.0);
    float rimN = max(dot(N, rimDir), 0.0);
    rgb = clay * (0.24 + 0.68 * keyN + 0.32 * fillN + 0.18 * rimN);
  } else {
    vec3 f0 = mix(vec3(0.04), base, metal);
    rgb = base * (1.0 - metal) * (mix(0.30, 0.72, step(0.70, rough)) + 0.12 * max(dot(N, uUp), 0.0) + 0.06 * max(dot(N, -uUp), 0.0));
    rgb += lit(N, V, keyDir, base, f0, rough, metal) * 1.55;
    rgb += lit(N, V, fillDir, base, f0, rough, metal) * 0.85;
    rgb += lit(N, V, rimDir, base, f0, rough, metal) * 0.38;

    vec3 R = reflect(-V, N);
    rgb += studio(R, rough, metal) * fresnel(f0, nv) * (1.0 - rough * 0.35);
    if (coat > 0.0) {
      rgb += studio(R, 0.12, 0.0) * fresnel(vec3(0.048), nv) * coat * 0.95;
    }
    // Soft highlight shoulder
    rgb = rgb / (vec3(1.0) + max(rgb - vec3(0.8), vec3(0.0)) * 0.28);
  }

  float outAlpha = alpha * uFade;
  if (uWireMode > 0) {
    vec3 d = fwidth(vBary);
    vec3 a3 = smoothstep(vec3(0.0), d * 1.35, vBary);
    float edge = 1.0 - min(min(a3.x, a3.y), a3.z);
    vec3 wireCol = uShadeMode == 1 ? vec3(0.10, 0.14, 0.20) : vec3(0.18, 0.68, 0.98);
    if (uWireMode == 2) {
      if (edge < 0.08) discard;
      rgb = wireCol;
      outAlpha = edge * uFade;
    } else {
      rgb = mix(rgb, wireCol, edge * 0.72);
    }
  }
  outColor = vec4(linearToSrgb(clamp(rgb, 0.0, 1.0)), outAlpha);
}
`;function A(t){let e=t/255;return e<=0.04045?e/12.92:Math.pow((e+0.055)/1.055,2.4)}var Y=[A(77),A(83),A(94)],X=[A(53),A(58),A(67)],J=[A(245),A(246),A(248)],Q=[A(225),A(228),A(233)];function U(t,e,n){let r=t.createShader(e);if(!r)throw Error("createShader failed");if(t.shaderSource(r,n),t.compileShader(r),!t.getShaderParameter(r,t.COMPILE_STATUS)){let i=t.getShaderInfoLog(r)||"shader compile error";throw t.deleteShader(r),Error(i)}return r}function _(t,e,n){let r=U(t,t.VERTEX_SHADER,e),i=U(t,t.FRAGMENT_SHADER,n),o=t.createProgram();if(!o)throw Error("createProgram failed");if(t.attachShader(o,r),t.attachShader(o,i),t.linkProgram(o),t.deleteShader(r),t.deleteShader(i),!t.getProgramParameter(o,t.LINK_STATUS)){let s=t.getProgramInfoLog(o)||"program link error";throw t.deleteProgram(o),Error(s)}return o}function Z(t,e){let n=new Float32Array(16);for(let r=0;r<4;r++)for(let i=0;i<4;i++)n[r*4+i]=t[0+i]*e[r*4+0]+t[4+i]*e[r*4+1]+t[8+i]*e[r*4+2]+t[12+i]*e[r*4+3];return n}function tt(t,e,n,r){let i=1/Math.tan(t*0.5),o=1/(n-r),s=new Float32Array(16);return s[0]=i/e,s[5]=i,s[10]=(r+n)*o,s[11]=-1,s[14]=2*r*n*o,s}function N(t){let e=Math.hypot(t[0],t[1],t[2])||1;return[t[0]/e,t[1]/e,t[2]/e]}function W(t,e){return[t[1]*e[2]-t[2]*e[1],t[2]*e[0]-t[0]*e[2],t[0]*e[1]-t[1]*e[0]]}function F(t,e){return t[0]*e[0]+t[1]*e[1]+t[2]*e[2]}class et{container;canvas;gl=null;bgProg=null;bgVao=null;uBgTop=null;uBgBot=null;prog=null;uMvp=null;uEye=null;uRight=null;uUp=null;uFwd=null;uFade=null;uWireMode=null;uShadeMode=null;worker=null;boardBatch=null;partBatches=[];activeKey="";lastMeshId="";nextJobId=1;latestSolidJobId=0;latestIsRough=!1;partsTotal=0;partsDone=0;center=[0,0,0];target=[0,0,0];radius=50;dist=120;yaw=0.6;pitch=0.7;hasFitted=!1;userMoved=!1;rough=!1;lightTheme=!1;wireMode="off";shadeMode="studio";restTimer;refined;dirty=!1;rafId=0;pointers=new Map;pinchDist=0;resizeObs;cbs;hand;corners=[];boardCornerCount=0;tapAt=null;pose(t,e){let n=Math.cos(this.pitch),r=Math.sin(this.pitch),i=Math.cos(this.yaw),o=Math.sin(this.yaw),s=this.target,a=[s[0]+this.dist*n*o,s[1]-this.dist*n*i,s[2]+this.dist*r],h=N([s[0]-a[0],s[1]-a[1],s[2]-a[2]]),c=Math.abs(h[2])>0.99?[0,1,0]:[0,0,1],l=N(W(h,c)),d=W(l,h),b=new Float32Array([l[0],d[0],-h[0],0,l[1],d[1],-h[1],0,l[2],d[2],-h[2],0,-F(l,a),-F(d,a),F(h,a),1]),f=Math.max(0.01,this.dist*0.01),v=Math.max(this.dist*12,this.radius*24);return{eye:a,fwd:h,right:l,up:d,mvp:Z(tt(L,t/e,f,v),b)}}lens(t){let e=this.canvas.clientWidth,n=this.canvas.clientHeight;if(!t||!e||!n)return null;let{eye:r,fwd:i,right:o,up:s}=this.pose(e,n),a=[t[0]-r[0],t[1]-r[1],t[2]-r[2]],h=F(a,i);if(h<=this.dist*0.01)return null;let c=n/2/Math.tan(L/2)/h;return{w:e,h:n,x:e/2+F(a,o)*c,y:n/2-F(a,s)*c,scale:c}}place(t){let e=this.canvas.clientWidth,n=this.canvas.clientHeight;if(!e||!n)return;let{eye:r,fwd:i,right:o,up:s}=this.pose(e,n),a=Math.tan(L/2)/(n/2),h=(t[0]-e/2)*a,c=(n/2-t[1])*a,l=[0,1,2].map((b)=>i[b]+o[b]*h+s[b]*c),d=1/0;for(let b of this.corners){let f=V(b,r,l);if(f!==null&&f<d)d=f}if(d===1/0)d=this.dist;return[r[0]+l[0]*d,r[1]+l[1]*d,r[2]+l[2]*d]}hubPose(){let t=Array.from(this.pose(this.canvas.clientWidth||1,this.canvas.clientHeight||1).mvp);for(let e=0;e<4;e++)t[e*4+2]=(t[e*4+2]+t[e*4+3])/2;return t.map((e,n)=>n<12?e/1000*(n>=4&&n<8?-1:1):e)}size(){return[this.canvas.clientWidth,this.canvas.clientHeight]}line;constructor(t,e={}){this.container=t;this.cbs=e,this.canvas=document.createElement("canvas"),this.canvas.className="bp-viewer-canvas",this.canvas.style.width="100%",this.canvas.style.height="100%",this.canvas.style.display="block",this.canvas.style.touchAction="none",t.appendChild(this.canvas);let n=this.canvas.getContext("webgl2",{antialias:!0,alpha:!1,preserveDrawingBuffer:!0});if(n)this.gl=n,this.bgProg=_(n,H,O),this.bgVao=n.createVertexArray(),this.uBgTop=n.getUniformLocation(this.bgProg,"uBgTop"),this.uBgBot=n.getUniformLocation(this.bgProg,"uBgBot"),this.prog=_(n,K,j),this.uMvp=n.getUniformLocation(this.prog,"uMvp"),this.uEye=n.getUniformLocation(this.prog,"uEye"),this.uRight=n.getUniformLocation(this.prog,"uRight"),this.uUp=n.getUniformLocation(this.prog,"uUp"),this.uFwd=n.getUniformLocation(this.prog,"uFwd"),this.uFade=n.getUniformLocation(this.prog,"uFade"),this.uWireMode=n.getUniformLocation(this.prog,"uWireMode"),this.uShadeMode=n.getUniformLocation(this.prog,"uShadeMode"),n.enable(n.DEPTH_TEST),n.blendFunc(n.SRC_ALPHA,n.ONE_MINUS_SRC_ALPHA);else this.cbs.onStatus?.("WebGL2 is unavailable in this browser");try{this.worker=new Worker(C("mesh-worker.js"),{type:"module"}),this.worker.onmessage=(r)=>this.onWorkerMessage(r.data)}catch{this.cbs.onStatus?.("3D worker unavailable")}if(this.resizeObs=new ResizeObserver(()=>this.scheduleDraw()),this.resizeObs.observe(this.canvas),e.hand)this.hand=e.hand({canvas:this.canvas,draw:()=>{this.draw(performance.now())},view:(r)=>this.lens(r),place:(r)=>this.place(r),waits:()=>{if(this.rough)this.say(this.t("viewer.detail.mark","Marks can be placed once the full detail is here"));return this.rough},panBy:(r,i)=>{this.slide(r,i),this.scheduleDraw()},keep:()=>{let r=[...this.target];return()=>{r.forEach((i,o)=>{this.target[o]=i}),this.scheduleDraw()}}});this.canvas.addEventListener("pointerdown",this.onPointerDown),this.canvas.addEventListener("pointermove",this.onPointerMove),this.canvas.addEventListener("pointerup",this.onPointerUp),this.canvas.addEventListener("pointercancel",this.onPointerUp),this.canvas.addEventListener("wheel",this.onWheel,{passive:!1}),this.canvas.addEventListener("dblclick",this.onDblClick),this.canvas.addEventListener("contextmenu",this.onContextMenu)}shows(t){return this.activeKey===t&&!!this.boardBatch}keptToken(){return this.activeKey&&this.lastMeshId?`${this.activeKey}	${this.lastMeshId}`:""}setTheme(t){if(this.lightTheme!==t)this.lightTheme=t,this.scheduleDraw()}getWireframe(){return this.wireMode}setWireframe(t){if(this.wireMode!==t)this.wireMode=t,this.scheduleDraw()}cycleWireframe(){let t=this.wireMode==="off"?"overlay":this.wireMode==="overlay"?"only":"off";return this.setWireframe(t),t}getShading(){return this.shadeMode}setShading(t){if(this.shadeMode!==t)this.shadeMode=t,this.scheduleDraw()}cycleShading(){let t=this.shadeMode==="studio"?"clay":this.shadeMode==="clay"?"normals":"studio";return this.setShading(t),t}loadRawMesh(t,e,n,r,i,o){if(!this.gl)return;let s=this.activeKey===t;if(this.activeKey=t,!s)this.hasFitted=!1,this.userMoved=!1,this.refined=void 0;if(this.clearParts(),this.rough=!1,this.hand)this.corners=[e],this.boardCornerCount=1;let a=Math.floor(e.length/9),h=new Uint32Array(a);for(let b=0;b<a;b++){let f=b*12,v=Math.max(0,Math.min(255,Math.round((r[f]??0.7)*255))),S=Math.max(0,Math.min(255,Math.round((r[f+1]??0.7)*255))),m=Math.max(0,Math.min(255,Math.round((r[f+2]??0.7)*255))),x=r[f+3]??1,u=Math.max(0,Math.min(255,Math.round((1-x)*255)));h[b]=(u<<24|v<<16|S<<8|m)>>>0}this.boardBatch=this.uploadBatch(e,n,h,0,this.boardBatch);let c=[i[0],i[1],i[2]],l=Math.max(o,0.001),d=!this.hasFitted||!this.userMoved||this.needsRefit(c,l);if(this.center=c,this.radius=l,d)this.target=[c[0],c[1],c[2]],this.fit();this.cbs.onStatus?.(""),this.scheduleDraw()}needsRefit(t,e){return Math.hypot(t[0]-this.center[0],t[1]-this.center[1],t[2]-this.center[2])>e*0.2||Math.abs(e-this.radius)>e*0.2}handleFrame(t){let e=typeof t.key==="string"?t.key:"";if(!e)return;let n=typeof t.meshEnc==="string"?t.meshEnc:typeof t.enc==="string"?t.enc:void 0;if(t.mesh instanceof Uint8Array&&typeof t.n==="number"&&!t.part){let r=this.activeKey===e;if(this.activeKey=e,!r)this.hasFitted=!1,this.userMoved=!1,this.refined=void 0;let i=t.same instanceof Uint8Array?new Uint8Array(t.same):void 0,o=t.level===0;if(this.lastMeshId=o?"":typeof t.id==="string"?t.id:E(t.mesh),this.clearParts(),!this.boardBatch||!r)this.cbs.onStatus?.("Building 3D model…");let s=new Uint8Array(t.mesh),a=t.faces instanceof Uint8Array?new Uint8Array(t.faces):void 0,h=[s.buffer];if(a)h.push(a.buffer);if(i)h.push(i.buffer);let c=this.nextJobId++;this.latestSolidJobId=c,this.latestIsRough=o,this.worker?.postMessage({id:c,kind:"solid",key:e,n:t.n,mesh:s,faces:a,same:i,enc:n,packed:t.packed===1},h);return}if(t.parts&&typeof t.parts==="object"&&!Array.isArray(t.parts)&&!(t.parts instanceof Uint8Array)){if(this.activeKey&&e!==this.activeKey)return;if(this.activeKey=e,this.clearParts(),this.partsTotal=typeof t.parts.of==="number"?t.parts.of:0,this.partsDone=0,this.partsTotal>0)this.cbs.onStatus?.(`Loading parts 0/${this.partsTotal}…`);this.scheduleDraw();return}if(typeof t.part==="string"&&t.mesh instanceof Uint8Array&&t.at instanceof Uint8Array&&typeof t.n==="number"){if(this.activeKey&&e!==this.activeKey)return;let r=new Uint8Array(t.mesh),i=new Uint8Array(t.at),o=t.faces instanceof Uint8Array?new Uint8Array(t.faces):void 0,s=[r.buffer,i.buffer];if(o)s.push(o.buffer);this.worker?.postMessage({id:this.nextJobId++,kind:"part",key:e,partId:t.part,n:t.n,mesh:r,at:i,faces:o,packed:t.packed===1,enc:n,refs:Array.isArray(t.refs)?t.refs:[],done:typeof t.done==="number"?t.done:0},s)}}onWorkerMessage(t){if(t.error){this.cbs.onStatus?.(t.error);return}if(t.key!==this.activeKey||!this.gl)return;if(t.kind==="solid"){if(typeof t.id==="number"&&t.id<this.latestSolidJobId)return;let e=this.rough&&!!this.boardBatch;if(this.rough=this.latestIsRough,this.boardBatch=t.packed?this.uploadPackedBatch(t.packed,0,this.boardBatch):this.uploadBatch(t.positions,t.normals,t.colors,0,this.boardBatch),this.hand)this.corners.length=0,this.keepCorners(t),this.boardCornerCount=this.corners.length;let n=[t.center[0],t.center[1],t.center[2]],r=t.radius,i=!this.hasFitted||!e&&(!this.userMoved||this.needsRefit(n,r));if(this.center=n,this.radius=r,i)this.target=[n[0],n[1],n[2]],this.fit();if(this.cbs.onStatus?.(""),e)this.rest();if(this.rough||e)this.say(this.rough?this.t("gpui.c.solid.sharpening","Loading detail…"):"");this.scheduleDraw()}else if(t.kind==="part"){let e=t.packed?this.uploadPackedBatch(t.packed,performance.now(),null):this.uploadBatch(t.positions,t.normals,t.colors,performance.now(),null);if(e)this.partBatches.push(e);if(this.hand)this.keepCorners(t);if(this.partsDone=t.done||this.partsDone+1,this.partsTotal>0&&this.partsDone<this.partsTotal)this.cbs.onStatus?.(`Loading parts ${this.partsDone}/${this.partsTotal}…`,!0);else this.cbs.onStatus?.("",!0);this.scheduleDraw()}}upsertSubBatch(t,e,n,r,i){let o=this.gl;if(!o||r===0)return this.deleteSubBatch(i),null;let s=i?.vao??o.createVertexArray(),a=i?.posBuf??o.createBuffer(),h=i?.nrmBuf??o.createBuffer(),c=i?.colBuf??o.createBuffer();if(!s||!a||!h||!c)return null;let l=e instanceof Int16Array;return o.bindVertexArray(s),o.bindBuffer(o.ARRAY_BUFFER,a),o.bufferData(o.ARRAY_BUFFER,t,o.STATIC_DRAW),o.enableVertexAttribArray(0),o.vertexAttribPointer(0,3,o.FLOAT,!1,0,0),o.bindBuffer(o.ARRAY_BUFFER,h),o.bufferData(o.ARRAY_BUFFER,e,o.STATIC_DRAW),o.enableVertexAttribArray(1),o.vertexAttribPointer(1,3,l?o.SHORT:o.FLOAT,l,0,0),o.bindBuffer(o.ARRAY_BUFFER,c),o.bufferData(o.ARRAY_BUFFER,n,o.STATIC_DRAW),o.enableVertexAttribArray(2),o.vertexAttribPointer(2,4,o.UNSIGNED_BYTE,!0,0,0),o.bindVertexArray(null),{vao:s,posBuf:a,nrmBuf:h,colBuf:c,vertCount:r}}uploadPackedBatch(t,e,n){if(!this.gl)return null;let r=t.opaque?this.upsertSubBatch(t.opaque.positions,t.opaque.normals,t.opaque.colors,t.opaque.vertCount,n?.opaque??null):(this.deleteSubBatch(n?.opaque??null),null),i=t.translucent?this.upsertSubBatch(t.translucent.positions,t.translucent.normals,t.translucent.colors,t.translucent.vertCount,n?.translucent??null):(this.deleteSubBatch(n?.translucent??null),null);if(!r&&!i)return null;return{opaque:r,translucent:i,fadeStartMs:e}}uploadBatch(t,e,n,r,i=null){if(!this.gl)return null;let o=n.length,s=0,a=0;for(let u=0;u<o;u++)if(n[u]>>>24===0)s++;else a++;if(a===0||s===0){let u=new Uint8Array(o*12);for(let y=0;y<o;y++){let P=n[y],T=255-(P>>>24&255),M=P>>>16&255,w=P>>>8&255,k=P&255,g=y*12;u[g]=M,u[g+1]=w,u[g+2]=k,u[g+3]=T,u[g+4]=M,u[g+5]=w,u[g+6]=k,u[g+7]=T,u[g+8]=M,u[g+9]=w,u[g+10]=k,u[g+11]=T}if(a===0){this.deleteSubBatch(i?.translucent??null);let y=this.upsertSubBatch(t,e,u,o*3,i?.opaque??null);return y?{opaque:y,translucent:null,fadeStartMs:r}:null}else{this.deleteSubBatch(i?.opaque??null);let y=this.upsertSubBatch(t,e,u,o*3,i?.translucent??null);return y?{opaque:null,translucent:y,fadeStartMs:r}:null}}let h=new Float32Array(s*9),c=new Float32Array(s*9),l=new Uint8Array(s*12),d=new Float32Array(a*9),b=new Float32Array(a*9),f=new Uint8Array(a*12),v=0,S=0;for(let u=0;u<o;u++){let y=n[u],P=y>>>24&255,T=255-P,M=y>>>16&255,w=y>>>8&255,k=y&255,g=u*9;if(P===0){let D=v*9;for(let B=0;B<9;B++)h[D+B]=t[g+B],c[D+B]=e[g+B];let p=v*12;l[p]=M,l[p+1]=w,l[p+2]=k,l[p+3]=255,l[p+4]=M,l[p+5]=w,l[p+6]=k,l[p+7]=255,l[p+8]=M,l[p+9]=w,l[p+10]=k,l[p+11]=255,v++}else{let D=S*9;for(let B=0;B<9;B++)d[D+B]=t[g+B],b[D+B]=e[g+B];let p=S*12;f[p]=M,f[p+1]=w,f[p+2]=k,f[p+3]=T,f[p+4]=M,f[p+5]=w,f[p+6]=k,f[p+7]=T,f[p+8]=M,f[p+9]=w,f[p+10]=k,f[p+11]=T,S++}}let m=this.upsertSubBatch(h,c,l,s*3,i?.opaque??null),x=this.upsertSubBatch(d,b,f,a*3,i?.translucent??null);if(!m&&!x)return null;return{opaque:m,translucent:x,fadeStartMs:r}}deleteSubBatch(t){let e=this.gl;if(!e||!t)return;e.deleteVertexArray(t.vao),e.deleteBuffer(t.posBuf),e.deleteBuffer(t.nrmBuf),e.deleteBuffer(t.colBuf)}deleteBatch(t){if(!t)return;this.deleteSubBatch(t.opaque),this.deleteSubBatch(t.translucent)}keepCorners(t){if(t.packed){if(t.packed.opaque)this.corners.push(t.packed.opaque.positions);if(t.packed.translucent)this.corners.push(t.packed.translucent.positions)}else if(t.positions)this.corners.push(t.positions)}clearParts(){for(let t of this.partBatches)this.deleteBatch(t);this.partBatches=[],this.corners.length=this.boardCornerCount}fit(){this.setView("fit")}setView(t){let e=35*Math.PI/180,n=this.canvas.getBoundingClientRect(),r=n.width>1&&n.height>1?n.width/n.height:1,i=r<1?Math.atan(Math.tan(e*0.5)*r):e*0.5;this.dist=this.radius/Math.sin(i)*1.18,this.target=[this.center[0],this.center[1],this.center[2]];let{yaw:o,pitch:s}=I(t);this.yaw=o,this.pitch=s,this.hasFitted=!0,this.userMoved=!1,this.scheduleDraw()}snapPng(){return this.draw(performance.now()),new Promise((t)=>{this.canvas.toBlob((e)=>t(e),"image/png")})}moved(){this.userMoved=!0,this.cbs.onUserMove?.(),this.scheduleDraw(),this.rest()}rest(){clearTimeout(this.restTimer),this.restTimer=setTimeout(()=>this.rested(),z)}rested(){if(this.pointers.size)return this.rest();if(!this.userMoved||this.rough||!this.boardBatch||!/\.(step|stp)$/i.test(this.activeKey.split("|").slice(2).join("|")))return;let t=Math.tan(L/2)*this.dist*Math.max((this.canvas.clientWidth||1)/(this.canvas.clientHeight||1),1);if(t>=this.radius*q)return;let e=[...this.target],n=t*1.5,r=this.refined;if(r&&n*4>r.r&&Math.hypot(r.at[0]-e[0],r.at[1]-e[1],r.at[2]-e[2])+n<=r.r)return;this.refined={at:e,r:n},this.cbs.hub?.rpc("viewer.refine",{key:this.activeKey,at:e,r:n}).catch(()=>{})}scheduleDraw(){if(this.dirty)return;this.dirty=!0,this.rafId=requestAnimationFrame((t)=>{this.dirty=!1,this.rafId=0;let e=this.draw(t);if(this.hand?.paint(),e)this.scheduleDraw()})}drawSubBatch(t){if(!t||!this.gl)return;this.gl.bindVertexArray(t.vao),this.gl.drawArrays(this.gl.TRIANGLES,0,t.vertCount)}draw(t){let e=this.gl;if(!e||!this.prog)return!1;let n=this.canvas.getBoundingClientRect(),r=Math.max(1,Math.round(n.width)),i=Math.max(1,Math.round(n.height)),o=Math.min(window.devicePixelRatio||1,2),s=Math.round(r*o),a=Math.round(i*o);if(this.canvas.width!==s||this.canvas.height!==a)this.canvas.width=s,this.canvas.height=a;if(e.viewport(0,0,s,a),!this.boardBatch&&this.partBatches.length===0)return!1;if(e.depthMask(!0),e.clear(e.DEPTH_BUFFER_BIT),this.bgProg&&this.bgVao){e.disable(e.DEPTH_TEST),e.disable(e.BLEND),e.depthMask(!1),e.useProgram(this.bgProg);let m=this.lightTheme?J:Y,x=this.lightTheme?Q:X;e.uniform3f(this.uBgTop,m[0],m[1],m[2]),e.uniform3f(this.uBgBot,x[0],x[1],x[2]),e.bindVertexArray(this.bgVao),e.drawArrays(e.TRIANGLE_STRIP,0,4),e.bindVertexArray(null)}let{eye:h,fwd:c,right:l,up:d,mvp:b}=this.pose(s,a);e.useProgram(this.prog),e.uniformMatrix4fv(this.uMvp,!1,b),e.uniform3f(this.uEye,h[0],h[1],h[2]),e.uniform3f(this.uRight,l[0],l[1],l[2]),e.uniform3f(this.uUp,d[0],d[1],d[2]),e.uniform3f(this.uFwd,c[0],c[1],c[2]),e.uniform1i(this.uWireMode,this.wireMode==="only"?2:this.wireMode==="overlay"?1:0),e.uniform1i(this.uShadeMode,this.shadeMode==="normals"?2:this.shadeMode==="clay"?1:0);let f=!1,v=[],S=[];for(let m of this.partBatches){let x=t-m.fadeStartMs,u=m.fadeStartMs===0?1:Math.min(1,Math.max(0,x/300));if(u<1){if(f=!0,u>0)S.push({batch:m,fade:u})}else v.push(m)}if(e.enable(e.DEPTH_TEST),e.depthMask(!0),e.disable(e.BLEND),e.uniform1f(this.uFade,1),this.boardBatch)this.drawSubBatch(this.boardBatch.opaque);for(let m of v)this.drawSubBatch(m.opaque);if(e.colorMask(!1,!1,!1,!1),e.depthMask(!0),e.depthFunc(e.LESS),e.disable(e.BLEND),e.uniform1f(this.uFade,1),this.boardBatch)this.drawSubBatch(this.boardBatch.translucent);for(let m of v)this.drawSubBatch(m.translucent);if(e.colorMask(!0,!0,!0,!0),e.depthMask(!1),e.depthFunc(e.LEQUAL),e.enable(e.BLEND),this.boardBatch)this.drawSubBatch(this.boardBatch.translucent);for(let m of v)this.drawSubBatch(m.translucent);e.depthFunc(e.LESS);for(let{batch:m,fade:x}of S)e.uniform1f(this.uFade,x),this.drawSubBatch(m.opaque),this.drawSubBatch(m.translucent);return e.depthMask(!0),e.bindVertexArray(null),f}onPointerDown=(t)=>{if(this.canvas.setPointerCapture(t.pointerId),this.pointers.set(t.pointerId,{x:t.clientX,y:t.clientY,button:t.button,shift:t.shiftKey}),this.tapAt=this.pointers.size===1&&t.button===0?{id:t.pointerId,x:t.clientX,y:t.clientY}:null,this.hand?.down(t,this.pointers.size))return;if(this.pointers.size===2){let[e,n]=Array.from(this.pointers.values());this.pinchDist=Math.hypot(n.x-e.x,n.y-e.y)||1,this.pinchMid=[(e.x+n.x)/2,(e.y+n.y)/2]}};onPointerMove=(t)=>{let e=this.pointers.get(t.pointerId);if(!e)return;let n=t.clientX-e.x,r=t.clientY-e.y;if(e.x=t.clientX,e.y=t.clientY,this.hand?.move(t))return;if(this.tapAt&&Math.hypot(t.clientX-this.tapAt.x,t.clientY-this.tapAt.y)>6)this.tapAt=null;if(this.pointers.size===2){let[i,o]=Array.from(this.pointers.values()),s=Math.hypot(o.x-i.x,o.y-i.y)||1;if(this.pinchDist>0)this.dist=Math.max(Math.min(this.radius*0.015,0.5),Math.min(this.radius*20,this.dist*(this.pinchDist/s)));this.pinchDist=s;let a=[(i.x+o.x)/2,(i.y+o.y)/2];if(this.hand)this.slide(a[0]-this.pinchMid[0],a[1]-this.pinchMid[1]);this.pinchMid=a,this.moved();return}if(e.button===2||e.button===1||e.shift){let i=this.dist*0.0014,o=Math.cos(this.yaw),s=Math.sin(this.yaw);this.target[0]-=n*o*i,this.target[1]-=n*s*i,this.target[2]+=r*i}else this.yaw+=n*0.008,this.pitch=Math.max(-Math.PI*0.49,Math.min(Math.PI*0.49,this.pitch+r*0.008));this.moved()};pinchMid=[0,0];slide(t,e){let n=this.canvas.clientHeight||1,{right:r,up:i}=this.pose(this.canvas.clientWidth||1,n),o=2*this.dist*Math.tan(L/2)/n;for(let s of[0,1,2])this.target[s]+=(i[s]*e-r[s]*t)*o}onPointerUp=(t)=>{let e=this.hand?.up(t);if(this.pointers.delete(t.pointerId),!e&&this.hand&&t.type==="pointerup"&&this.tapAt?.id===t.pointerId){let n=this.canvas.getBoundingClientRect();this.hand.tapped([t.clientX-n.left,t.clientY-n.top])}if(this.tapAt=null,this.pointers.size<2)this.pinchDist=0};onWheel=(t)=>{t.preventDefault();let e=t.deltaY<0?0.8620689655172414:1.16;this.dist=Math.max(Math.min(this.radius*0.015,0.5),Math.min(this.radius*20,this.dist*e)),this.moved()};onDblClick=()=>{if(this.hand&&this.hand.mode!=="move")return;this.fit()};onContextMenu=(t)=>{t.preventDefault()};staysRough(t,e){if(!this.rough||!this.shows(t))return!1;return this.say(this.t("gpui.c.solid.rough","{why} — rough picture shown",{why:e}),!0),!0}t(t,e,n){return this.cbs.t?.(t,e,n)??e}say(t="",e=!1){if(!this.line){if(!t)return;this.line=document.createElement("div"),this.line.setAttribute("data-testid","viewer-detail"),this.container.appendChild(this.line)}this.line.className=e?"bp-v-detail is-warn":"bp-v-detail",this.line.textContent=t,this.line.hidden=!t}destroy(){if(this.hand?.destroy(),this.line?.remove(),clearTimeout(this.restTimer),this.rafId)cancelAnimationFrame(this.rafId);if(this.resizeObs.disconnect(),this.canvas.removeEventListener("pointerdown",this.onPointerDown),this.canvas.removeEventListener("pointermove",this.onPointerMove),this.canvas.removeEventListener("pointerup",this.onPointerUp),this.canvas.removeEventListener("pointercancel",this.onPointerUp),this.canvas.removeEventListener("wheel",this.onWheel),this.canvas.removeEventListener("dblclick",this.onDblClick),this.canvas.removeEventListener("contextmenu",this.onContextMenu),this.deleteBatch(this.boardBatch),this.clearParts(),this.gl){if(this.bgVao)this.gl.deleteVertexArray(this.bgVao);if(this.bgProg)this.gl.deleteProgram(this.bgProg);if(this.prog)this.gl.deleteProgram(this.prog);this.gl.getExtension("WEBGL_lose_context")?.loseContext(),this.gl=null}this.worker?.terminate(),this.canvas.width=0,this.canvas.height=0,this.canvas.remove()}}export{et as Solid3DViewer};
