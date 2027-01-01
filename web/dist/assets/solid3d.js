function F(t){let e=2216829733,r=3421674724;for(let i=0;i<t.length;i++){e=(e^t[i])>>>0;let n=(e&65535)*435,o=(e>>>16)*435+(n>>>16);r=Math.imul(r,435)+(e<<8)+(o>>>16)>>>0,e=((o&65535)<<16|n&65535)>>>0}return r.toString(16).padStart(8,"0")+e.toString(16).padStart(8,"0")}var W=[[48,0,5791108,"b.fab"],[46,1,2550271,"b.crtyd","b.courtyard"],[34,2,49858,"b.paste"],[36,3,15250087,"b.silks","b.silkscreen"],[38,4,196590,"b.mask"],[31,5,5078980,"b.cu"],[6,6,8361568,"in6.cu"],[5,7,14181631,"in5.cu"],[4,8,5887065,"in4.cu"],[3,9,49858,"in3.cu"],[2,10,12714178,"in2.cu"],[1,11,12763648,"in1.cu"],[0,12,13120564,"f.cu"],[-1,13,14198848,"*.cu"],[39,14,14181631,"f.mask"],[35,15,11837594,"f.paste"],[37,16,15920545,"f.silks","f.silkscreen"],[47,17,16721634,"f.crtyd","f.courtyard"],[49,18,11513775,"f.fab"],[40,19,12763842,"dwgs.user","user.drawings"],[41,20,4882372,"cmts.user","user.comments"],[45,21,16721634,"margin"],[44,22,13685453,"edge.cuts"],[1001,23,14737632,"via"],[1000,24,1118481,"hole"],[42,25,5096554,"eco1.user","user.eco1"],[43,26,12890189,"eco2.user","user.eco2"],[32,27,5791108,"b.adhes","b.adhesive"],[33,28,11513775,"f.adhes","f.adhesive"]],E=new Map;for(let[t,e,r,...i]of W){if(t>=0)E.set(t,[e,r]);for(let n of i)E.set(n,[e,r])}function R(t,e="",r=import.meta.url){let i=t.replace(/^\/+/,""),n=e?`#${e}`:"";if(r.startsWith("http://")||r.startsWith("https://"))return new URL(i,r).pathname+n;return["","assets",i].join("/")+n}function V(t){switch(t){case"top":return{yaw:0,pitch:Math.PI*0.499};case"bottom":return{yaw:0,pitch:-Math.PI*0.499};case"front":return{yaw:0,pitch:0};case"right":return{yaw:Math.PI*0.5,pitch:0};case"back":return{yaw:Math.PI,pitch:0};case"left":return{yaw:-Math.PI*0.5,pitch:0};case"iso":case"fit":default:return{yaw:0.6,pitch:0.7}}}function U(t,e,r){let i=1/0;for(let n=0;n+8<t.length;n+=9){let o=t[n],s=t[n+1],a=t[n+2],c=t[n+3]-o,h=t[n+4]-s,m=t[n+5]-a,d=t[n+6]-o,u=t[n+7]-s,g=t[n+8]-a,y=r[1]*g-r[2]*u,D=r[2]*d-r[0]*g,p=r[0]*u-r[1]*d,l=c*y+h*D+m*p;if(Math.abs(l)<0.000000000001)continue;let x=e[0]-o,B=e[1]-s,P=e[2]-a,v=(x*y+B*D+P*p)/l;if(v<0||v>1)continue;let M=B*m-P*h,w=P*c-x*m,S=x*h-B*c,b=(r[0]*M+r[1]*w+r[2]*S)/l;if(b<0||v+b>1)continue;let f=(d*M+u*w+g*S)/l;if(f>0&&f<i)i=f}return i<1/0?i:null}var T=35*Math.PI/180,G=`#version 300 es
precision highp float;
out vec2 vUv;
void main() {
  float x = (gl_VertexID & 1) == 0 ? -1.0 : 1.0;
  float y = (gl_VertexID & 2) == 0 ? -1.0 : 1.0;
  vUv = vec2(x * 0.5 + 0.5, 1.0 - (y * 0.5 + 0.5));
  gl_Position = vec4(x, y, 0.0, 1.0);
}
`,z=`#version 300 es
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
`,O=`#version 300 es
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
`,H=`#version 300 es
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
`;function A(t){let e=t/255;return e<=0.04045?e/12.92:Math.pow((e+0.055)/1.055,2.4)}var q=[A(77),A(83),A(94)],K=[A(53),A(58),A(67)],j=[A(245),A(246),A(248)],Y=[A(225),A(228),A(233)];function C(t,e,r){let i=t.createShader(e);if(!i)throw Error("createShader failed");if(t.shaderSource(i,r),t.compileShader(i),!t.getShaderParameter(i,t.COMPILE_STATUS)){let n=t.getShaderInfoLog(i)||"shader compile error";throw t.deleteShader(i),Error(n)}return i}function I(t,e,r){let i=C(t,t.VERTEX_SHADER,e),n=C(t,t.FRAGMENT_SHADER,r),o=t.createProgram();if(!o)throw Error("createProgram failed");if(t.attachShader(o,i),t.attachShader(o,n),t.linkProgram(o),t.deleteShader(i),t.deleteShader(n),!t.getProgramParameter(o,t.LINK_STATUS)){let s=t.getProgramInfoLog(o)||"program link error";throw t.deleteProgram(o),Error(s)}return o}function X(t,e){let r=new Float32Array(16);for(let i=0;i<4;i++)for(let n=0;n<4;n++)r[i*4+n]=t[0+n]*e[i*4+0]+t[4+n]*e[i*4+1]+t[8+n]*e[i*4+2]+t[12+n]*e[i*4+3];return r}function J(t,e,r,i){let n=1/Math.tan(t*0.5),o=1/(r-i),s=new Float32Array(16);return s[0]=n/e,s[5]=n,s[10]=(i+r)*o,s[11]=-1,s[14]=2*i*r*o,s}function _(t){let e=Math.hypot(t[0],t[1],t[2])||1;return[t[0]/e,t[1]/e,t[2]/e]}function N(t,e){return[t[1]*e[2]-t[2]*e[1],t[2]*e[0]-t[0]*e[2],t[0]*e[1]-t[1]*e[0]]}function L(t,e){return t[0]*e[0]+t[1]*e[1]+t[2]*e[2]}class Q{canvas;gl=null;bgProg=null;bgVao=null;uBgTop=null;uBgBot=null;prog=null;uMvp=null;uEye=null;uRight=null;uUp=null;uFwd=null;uFade=null;uWireMode=null;uShadeMode=null;worker=null;boardBatch=null;partBatches=[];activeKey="";lastMeshId="";nextJobId=1;partsTotal=0;partsDone=0;center=[0,0,0];target=[0,0,0];radius=50;dist=120;yaw=0.6;pitch=0.7;lightTheme=!1;wireMode="off";shadeMode="studio";dirty=!1;rafId=0;pointers=new Map;pinchDist=0;resizeObs;cbs;hand;corners=[];tapAt=null;pose(t,e){let r=Math.cos(this.pitch),i=Math.sin(this.pitch),n=Math.cos(this.yaw),o=Math.sin(this.yaw),s=this.target,a=[s[0]+this.dist*r*o,s[1]-this.dist*r*n,s[2]+this.dist*i],c=_([s[0]-a[0],s[1]-a[1],s[2]-a[2]]),h=Math.abs(c[2])>0.99?[0,1,0]:[0,0,1],m=_(N(c,h)),d=N(m,c),u=new Float32Array([m[0],d[0],-c[0],0,m[1],d[1],-c[1],0,m[2],d[2],-c[2],0,-L(m,a),-L(d,a),L(c,a),1]),g=Math.max(0.01,this.dist*0.01),y=Math.max(this.dist*12,this.radius*24);return{eye:a,fwd:c,right:m,up:d,mvp:X(J(T,t/e,g,y),u)}}lens(t){let e=this.canvas.clientWidth,r=this.canvas.clientHeight;if(!t||!e||!r)return null;let{eye:i,fwd:n,right:o,up:s}=this.pose(e,r),a=[t[0]-i[0],t[1]-i[1],t[2]-i[2]],c=L(a,n);if(c<=this.dist*0.01)return null;let h=r/2/Math.tan(T/2)/c;return{w:e,h:r,x:e/2+L(a,o)*h,y:r/2-L(a,s)*h,scale:h}}place(t){let e=this.canvas.clientWidth,r=this.canvas.clientHeight;if(!e||!r)return;let{eye:i,fwd:n,right:o,up:s}=this.pose(e,r),a=Math.tan(T/2)/(r/2),c=(t[0]-e/2)*a,h=(r/2-t[1])*a,m=[0,1,2].map((u)=>n[u]+o[u]*c+s[u]*h),d=1/0;for(let u of this.corners){let g=U(u,i,m);if(g!==null&&g<d)d=g}if(d===1/0)d=this.dist;return[i[0]+m[0]*d,i[1]+m[1]*d,i[2]+m[2]*d]}hubPose(){let t=Array.from(this.pose(this.canvas.clientWidth||1,this.canvas.clientHeight||1).mvp);for(let e=0;e<4;e++)t[e*4+2]=(t[e*4+2]+t[e*4+3])/2;return t.map((e,r)=>r<12?e/1000*(r>=4&&r<8?-1:1):e)}size(){return[this.canvas.clientWidth,this.canvas.clientHeight]}constructor(t,e={}){this.cbs=e,this.canvas=document.createElement("canvas"),this.canvas.className="bp-viewer-canvas",this.canvas.style.width="100%",this.canvas.style.height="100%",this.canvas.style.display="block",this.canvas.style.touchAction="none",t.appendChild(this.canvas);let r=this.canvas.getContext("webgl2",{antialias:!0,alpha:!1,preserveDrawingBuffer:!0});if(r)this.gl=r,this.bgProg=I(r,G,z),this.bgVao=r.createVertexArray(),this.uBgTop=r.getUniformLocation(this.bgProg,"uBgTop"),this.uBgBot=r.getUniformLocation(this.bgProg,"uBgBot"),this.prog=I(r,O,H),this.uMvp=r.getUniformLocation(this.prog,"uMvp"),this.uEye=r.getUniformLocation(this.prog,"uEye"),this.uRight=r.getUniformLocation(this.prog,"uRight"),this.uUp=r.getUniformLocation(this.prog,"uUp"),this.uFwd=r.getUniformLocation(this.prog,"uFwd"),this.uFade=r.getUniformLocation(this.prog,"uFade"),this.uWireMode=r.getUniformLocation(this.prog,"uWireMode"),this.uShadeMode=r.getUniformLocation(this.prog,"uShadeMode"),r.enable(r.DEPTH_TEST),r.blendFunc(r.SRC_ALPHA,r.ONE_MINUS_SRC_ALPHA);else this.cbs.onStatus?.("WebGL2 is unavailable in this browser");try{this.worker=new Worker(R("mesh-worker.js"),{type:"module"}),this.worker.onmessage=(i)=>this.onWorkerMessage(i.data)}catch{this.cbs.onStatus?.("3D worker unavailable")}if(this.resizeObs=new ResizeObserver(()=>this.scheduleDraw()),this.resizeObs.observe(this.canvas),e.hand)this.hand=e.hand({canvas:this.canvas,draw:()=>{this.draw(performance.now())},view:(i)=>this.lens(i),place:(i)=>this.place(i),panBy:(i,n)=>{this.slide(i,n),this.scheduleDraw()},keep:()=>{let i=[...this.target];return()=>{i.forEach((n,o)=>{this.target[o]=n}),this.scheduleDraw()}}});this.canvas.addEventListener("pointerdown",this.onPointerDown),this.canvas.addEventListener("pointermove",this.onPointerMove),this.canvas.addEventListener("pointerup",this.onPointerUp),this.canvas.addEventListener("pointercancel",this.onPointerUp),this.canvas.addEventListener("wheel",this.onWheel,{passive:!1}),this.canvas.addEventListener("dblclick",this.onDblClick),this.canvas.addEventListener("contextmenu",this.onContextMenu)}keptToken(){return this.activeKey&&this.lastMeshId?`${this.activeKey}	${this.lastMeshId}`:""}setTheme(t){if(this.lightTheme!==t)this.lightTheme=t,this.scheduleDraw()}getWireframe(){return this.wireMode}setWireframe(t){if(this.wireMode!==t)this.wireMode=t,this.scheduleDraw()}cycleWireframe(){let t=this.wireMode==="off"?"overlay":this.wireMode==="overlay"?"only":"off";return this.setWireframe(t),t}getShading(){return this.shadeMode}setShading(t){if(this.shadeMode!==t)this.shadeMode=t,this.scheduleDraw()}cycleShading(){let t=this.shadeMode==="studio"?"clay":this.shadeMode==="clay"?"normals":"studio";return this.setShading(t),t}loadRawMesh(t,e,r,i,n,o){if(!this.gl)return;this.activeKey=t,this.clearParts(),this.deleteBatch(this.boardBatch);let s=Math.floor(e.length/9),a=new Uint32Array(s);for(let c=0;c<s;c++){let h=c*12,m=Math.max(0,Math.min(255,Math.round((i[h]??0.7)*255))),d=Math.max(0,Math.min(255,Math.round((i[h+1]??0.7)*255))),u=Math.max(0,Math.min(255,Math.round((i[h+2]??0.7)*255))),g=i[h+3]??1,y=Math.max(0,Math.min(255,Math.round((1-g)*255)));a[c]=(y<<24|m<<16|d<<8|u)>>>0}this.boardBatch=this.uploadBatch(e,r,a,0),this.center=[n[0],n[1],n[2]],this.target=[n[0],n[1],n[2]],this.radius=Math.max(o,0.001),this.fit(),this.cbs.onStatus?.(""),this.scheduleDraw()}handleFrame(t){let e=typeof t.key==="string"?t.key:"";if(!e)return;if(t.mesh instanceof Uint8Array&&typeof t.n==="number"&&!t.part){this.activeKey=e;let r=t.same instanceof Uint8Array?new Uint8Array(t.same):void 0;this.lastMeshId=r&&typeof t.id==="string"?t.id:F(t.mesh),this.clearParts(),this.cbs.onStatus?.("Building 3D model…");let i=new Uint8Array(t.mesh),n=t.faces instanceof Uint8Array?new Uint8Array(t.faces):void 0,o=[i.buffer];if(n)o.push(n.buffer);if(r)o.push(r.buffer);this.worker?.postMessage({id:this.nextJobId++,kind:"solid",key:e,n:t.n,mesh:i,faces:n,same:r},o);return}if(t.parts&&typeof t.parts==="object"&&!Array.isArray(t.parts)&&!(t.parts instanceof Uint8Array)){if(this.activeKey&&e!==this.activeKey)return;if(this.activeKey=e,this.clearParts(),this.partsTotal=typeof t.parts.of==="number"?t.parts.of:0,this.partsDone=0,this.partsTotal>0)this.cbs.onStatus?.(`Loading parts 0/${this.partsTotal}…`);this.scheduleDraw();return}if(typeof t.part==="string"&&t.mesh instanceof Uint8Array&&t.at instanceof Uint8Array&&typeof t.n==="number"){if(this.activeKey&&e!==this.activeKey)return;let r=new Uint8Array(t.mesh),i=new Uint8Array(t.at),n=t.faces instanceof Uint8Array?new Uint8Array(t.faces):void 0,o=[r.buffer,i.buffer];if(n)o.push(n.buffer);this.worker?.postMessage({id:this.nextJobId++,kind:"part",key:e,partId:t.part,n:t.n,mesh:r,at:i,faces:n,refs:Array.isArray(t.refs)?t.refs:[],done:typeof t.done==="number"?t.done:0},o)}}onWorkerMessage(t){if(t.error){this.cbs.onStatus?.(t.error);return}if(t.key!==this.activeKey||!this.gl)return;if(t.kind==="solid"){if(this.deleteBatch(this.boardBatch),this.boardBatch=this.uploadBatch(t.positions,t.normals,t.colors,0),this.hand)this.corners=[t.positions];this.center=[t.center[0],t.center[1],t.center[2]],this.target=[t.center[0],t.center[1],t.center[2]],this.radius=t.radius,this.fit(),this.cbs.onStatus?.(""),this.scheduleDraw()}else if(t.kind==="part"){let e=this.uploadBatch(t.positions,t.normals,t.colors,performance.now());if(e)this.partBatches.push(e);if(this.hand)this.corners.push(t.positions);if(this.partsDone=t.done||this.partsDone+1,this.partsTotal>0&&this.partsDone<this.partsTotal)this.cbs.onStatus?.(`Loading parts ${this.partsDone}/${this.partsTotal}…`,!0);else this.cbs.onStatus?.("",!0);this.scheduleDraw()}}createSubBatch(t,e,r,i){let n=this.gl;if(!n||i===0)return null;let o=n.createVertexArray(),s=n.createBuffer(),a=n.createBuffer(),c=n.createBuffer();if(!o||!s||!a||!c)return null;return n.bindVertexArray(o),n.bindBuffer(n.ARRAY_BUFFER,s),n.bufferData(n.ARRAY_BUFFER,t,n.STATIC_DRAW),n.enableVertexAttribArray(0),n.vertexAttribPointer(0,3,n.FLOAT,!1,0,0),n.bindBuffer(n.ARRAY_BUFFER,a),n.bufferData(n.ARRAY_BUFFER,e,n.STATIC_DRAW),n.enableVertexAttribArray(1),n.vertexAttribPointer(1,3,n.FLOAT,!1,0,0),n.bindBuffer(n.ARRAY_BUFFER,c),n.bufferData(n.ARRAY_BUFFER,r,n.STATIC_DRAW),n.enableVertexAttribArray(2),n.vertexAttribPointer(2,4,n.UNSIGNED_BYTE,!0,0,0),n.bindVertexArray(null),{vao:o,posBuf:s,nrmBuf:a,colBuf:c,vertCount:i}}uploadBatch(t,e,r,i){if(!this.gl)return null;let n=r.length,o=0,s=0;for(let l=0;l<n;l++)if(r[l]>>>24===0)o++;else s++;if(s===0||o===0){let l=new Uint8Array(n*12);for(let B=0;B<n;B++){let P=r[B],v=255-(P>>>24&255),M=P>>>16&255,w=P>>>8&255,S=P&255,b=B*12;l[b]=M,l[b+1]=w,l[b+2]=S,l[b+3]=v,l[b+4]=M,l[b+5]=w,l[b+6]=S,l[b+7]=v,l[b+8]=M,l[b+9]=w,l[b+10]=S,l[b+11]=v}let x=this.createSubBatch(t,e,l,n*3);if(!x)return null;return s===0?{opaque:x,translucent:null,fadeStartMs:i}:{opaque:null,translucent:x,fadeStartMs:i}}let a=new Float32Array(o*9),c=new Float32Array(o*9),h=new Uint8Array(o*12),m=new Float32Array(s*9),d=new Float32Array(s*9),u=new Uint8Array(s*12),g=0,y=0;for(let l=0;l<n;l++){let x=r[l],B=x>>>24&255,P=255-B,v=x>>>16&255,M=x>>>8&255,w=x&255,S=l*9;if(B===0){let b=g*9;for(let k=0;k<9;k++)a[b+k]=t[S+k],c[b+k]=e[S+k];let f=g*12;h[f]=v,h[f+1]=M,h[f+2]=w,h[f+3]=255,h[f+4]=v,h[f+5]=M,h[f+6]=w,h[f+7]=255,h[f+8]=v,h[f+9]=M,h[f+10]=w,h[f+11]=255,g++}else{let b=y*9;for(let k=0;k<9;k++)m[b+k]=t[S+k],d[b+k]=e[S+k];let f=y*12;u[f]=v,u[f+1]=M,u[f+2]=w,u[f+3]=P,u[f+4]=v,u[f+5]=M,u[f+6]=w,u[f+7]=P,u[f+8]=v,u[f+9]=M,u[f+10]=w,u[f+11]=P,y++}}let D=this.createSubBatch(a,c,h,o*3),p=this.createSubBatch(m,d,u,s*3);if(!D&&!p)return null;return{opaque:D,translucent:p,fadeStartMs:i}}deleteSubBatch(t){let e=this.gl;if(!e||!t)return;e.deleteVertexArray(t.vao),e.deleteBuffer(t.posBuf),e.deleteBuffer(t.nrmBuf),e.deleteBuffer(t.colBuf)}deleteBatch(t){if(!t)return;this.deleteSubBatch(t.opaque),this.deleteSubBatch(t.translucent)}clearParts(){for(let t of this.partBatches)this.deleteBatch(t);this.partBatches=[],this.corners=this.corners.slice(0,1)}fit(){this.setView("fit")}setView(t){let e=35*Math.PI/180,r=this.canvas.getBoundingClientRect(),i=r.width>1&&r.height>1?r.width/r.height:1,n=i<1?Math.atan(Math.tan(e*0.5)*i):e*0.5;this.dist=this.radius/Math.sin(n)*1.18,this.target=[this.center[0],this.center[1],this.center[2]];let{yaw:o,pitch:s}=V(t);this.yaw=o,this.pitch=s,this.scheduleDraw()}snapPng(){return this.draw(performance.now()),new Promise((t)=>{this.canvas.toBlob((e)=>t(e),"image/png")})}scheduleDraw(){if(this.dirty)return;this.dirty=!0,this.rafId=requestAnimationFrame((t)=>{this.dirty=!1,this.rafId=0;let e=this.draw(t);if(this.hand?.paint(),e)this.scheduleDraw()})}drawSubBatch(t){if(!t||!this.gl)return;this.gl.bindVertexArray(t.vao),this.gl.drawArrays(this.gl.TRIANGLES,0,t.vertCount)}draw(t){let e=this.gl;if(!e||!this.prog)return!1;let r=this.canvas.getBoundingClientRect(),i=Math.max(1,Math.round(r.width)),n=Math.max(1,Math.round(r.height)),o=Math.min(window.devicePixelRatio||1,2),s=Math.round(i*o),a=Math.round(n*o);if(this.canvas.width!==s||this.canvas.height!==a)this.canvas.width=s,this.canvas.height=a;if(e.viewport(0,0,s,a),!this.boardBatch&&this.partBatches.length===0)return!1;if(e.depthMask(!0),e.clear(e.DEPTH_BUFFER_BIT),this.bgProg&&this.bgVao){e.disable(e.DEPTH_TEST),e.disable(e.BLEND),e.depthMask(!1),e.useProgram(this.bgProg);let p=this.lightTheme?j:q,l=this.lightTheme?Y:K;e.uniform3f(this.uBgTop,p[0],p[1],p[2]),e.uniform3f(this.uBgBot,l[0],l[1],l[2]),e.bindVertexArray(this.bgVao),e.drawArrays(e.TRIANGLE_STRIP,0,4),e.bindVertexArray(null)}let{eye:c,fwd:h,right:m,up:d,mvp:u}=this.pose(s,a);e.useProgram(this.prog),e.uniformMatrix4fv(this.uMvp,!1,u),e.uniform3f(this.uEye,c[0],c[1],c[2]),e.uniform3f(this.uRight,m[0],m[1],m[2]),e.uniform3f(this.uUp,d[0],d[1],d[2]),e.uniform3f(this.uFwd,h[0],h[1],h[2]),e.uniform1i(this.uWireMode,this.wireMode==="only"?2:this.wireMode==="overlay"?1:0),e.uniform1i(this.uShadeMode,this.shadeMode==="normals"?2:this.shadeMode==="clay"?1:0);let g=!1,y=[],D=[];for(let p of this.partBatches){let l=t-p.fadeStartMs,x=p.fadeStartMs===0?1:Math.min(1,Math.max(0,l/300));if(x<1){if(g=!0,x>0)D.push({batch:p,fade:x})}else y.push(p)}if(e.enable(e.DEPTH_TEST),e.depthMask(!0),e.disable(e.BLEND),e.uniform1f(this.uFade,1),this.boardBatch)this.drawSubBatch(this.boardBatch.opaque);for(let p of y)this.drawSubBatch(p.opaque);if(e.colorMask(!1,!1,!1,!1),e.depthMask(!0),e.depthFunc(e.LESS),e.disable(e.BLEND),e.uniform1f(this.uFade,1),this.boardBatch)this.drawSubBatch(this.boardBatch.translucent);for(let p of y)this.drawSubBatch(p.translucent);if(e.colorMask(!0,!0,!0,!0),e.depthMask(!1),e.depthFunc(e.LEQUAL),e.enable(e.BLEND),this.boardBatch)this.drawSubBatch(this.boardBatch.translucent);for(let p of y)this.drawSubBatch(p.translucent);e.depthFunc(e.LESS);for(let{batch:p,fade:l}of D)e.uniform1f(this.uFade,l),this.drawSubBatch(p.opaque),this.drawSubBatch(p.translucent);return e.depthMask(!0),e.bindVertexArray(null),g}onPointerDown=(t)=>{if(this.canvas.setPointerCapture(t.pointerId),this.pointers.set(t.pointerId,{x:t.clientX,y:t.clientY,button:t.button,shift:t.shiftKey}),this.tapAt=this.pointers.size===1&&t.button===0?{id:t.pointerId,x:t.clientX,y:t.clientY}:null,this.hand?.down(t,this.pointers.size))return;if(this.pointers.size===2){let[e,r]=Array.from(this.pointers.values());this.pinchDist=Math.hypot(r.x-e.x,r.y-e.y)||1,this.pinchMid=[(e.x+r.x)/2,(e.y+r.y)/2]}};onPointerMove=(t)=>{let e=this.pointers.get(t.pointerId);if(!e)return;let r=t.clientX-e.x,i=t.clientY-e.y;if(e.x=t.clientX,e.y=t.clientY,this.hand?.move(t))return;if(this.tapAt&&Math.hypot(t.clientX-this.tapAt.x,t.clientY-this.tapAt.y)>6)this.tapAt=null;if(this.pointers.size===2){let[n,o]=Array.from(this.pointers.values()),s=Math.hypot(o.x-n.x,o.y-n.y)||1;if(this.pinchDist>0)this.dist=Math.max(Math.min(this.radius*0.015,0.5),Math.min(this.radius*20,this.dist*(this.pinchDist/s)));this.pinchDist=s;let a=[(n.x+o.x)/2,(n.y+o.y)/2];if(this.hand)this.slide(a[0]-this.pinchMid[0],a[1]-this.pinchMid[1]);this.pinchMid=a,this.cbs.onUserMove?.(),this.scheduleDraw();return}if(e.button===2||e.button===1||e.shift){let n=this.dist*0.0014,o=Math.cos(this.yaw),s=Math.sin(this.yaw);this.target[0]-=r*o*n,this.target[1]-=r*s*n,this.target[2]+=i*n}else this.yaw+=r*0.008,this.pitch=Math.max(-Math.PI*0.49,Math.min(Math.PI*0.49,this.pitch+i*0.008));this.cbs.onUserMove?.(),this.scheduleDraw()};pinchMid=[0,0];slide(t,e){let r=this.canvas.clientHeight||1,{right:i,up:n}=this.pose(this.canvas.clientWidth||1,r),o=2*this.dist*Math.tan(T/2)/r;for(let s of[0,1,2])this.target[s]+=(n[s]*e-i[s]*t)*o}onPointerUp=(t)=>{let e=this.hand?.up(t);if(this.pointers.delete(t.pointerId),!e&&this.hand&&t.type==="pointerup"&&this.tapAt?.id===t.pointerId){let r=this.canvas.getBoundingClientRect();this.hand.tapped([t.clientX-r.left,t.clientY-r.top])}if(this.tapAt=null,this.pointers.size<2)this.pinchDist=0};onWheel=(t)=>{t.preventDefault();let e=t.deltaY<0?0.8620689655172414:1.16;this.dist=Math.max(Math.min(this.radius*0.015,0.5),Math.min(this.radius*20,this.dist*e)),this.cbs.onUserMove?.(),this.scheduleDraw()};onDblClick=()=>{if(this.hand&&this.hand.mode!=="move")return;this.fit()};onContextMenu=(t)=>{t.preventDefault()};destroy(){if(this.hand?.destroy(),this.rafId)cancelAnimationFrame(this.rafId);if(this.resizeObs.disconnect(),this.canvas.removeEventListener("pointerdown",this.onPointerDown),this.canvas.removeEventListener("pointermove",this.onPointerMove),this.canvas.removeEventListener("pointerup",this.onPointerUp),this.canvas.removeEventListener("pointercancel",this.onPointerUp),this.canvas.removeEventListener("wheel",this.onWheel),this.canvas.removeEventListener("dblclick",this.onDblClick),this.canvas.removeEventListener("contextmenu",this.onContextMenu),this.deleteBatch(this.boardBatch),this.clearParts(),this.gl){if(this.bgVao)this.gl.deleteVertexArray(this.bgVao);if(this.bgProg)this.gl.deleteProgram(this.bgProg);if(this.prog)this.gl.deleteProgram(this.prog);this.gl.getExtension("WEBGL_lose_context")?.loseContext(),this.gl=null}this.worker?.terminate(),this.canvas.width=0,this.canvas.height=0,this.canvas.remove()}}export{Q as Solid3DViewer};
