function D(t){let e=2216829733,r=3421674724;for(let i=0;i<t.length;i++){e=(e^t[i])>>>0;let o=(e&65535)*435,n=(e>>>16)*435+(o>>>16);r=Math.imul(r,435)+(e<<8)+(n>>>16)>>>0,e=((n&65535)<<16|o&65535)>>>0}return r.toString(16).padStart(8,"0")+e.toString(16).padStart(8,"0")}var _=[[48,0,5791108,"b.fab"],[46,1,2550271,"b.crtyd","b.courtyard"],[34,2,49858,"b.paste"],[36,3,15250087,"b.silks","b.silkscreen"],[38,4,196590,"b.mask"],[31,5,5078980,"b.cu"],[6,6,8361568,"in6.cu"],[5,7,14181631,"in5.cu"],[4,8,5887065,"in4.cu"],[3,9,49858,"in3.cu"],[2,10,12714178,"in2.cu"],[1,11,12763648,"in1.cu"],[0,12,13120564,"f.cu"],[-1,13,14198848,"*.cu"],[39,14,14181631,"f.mask"],[35,15,11837594,"f.paste"],[37,16,15920545,"f.silks","f.silkscreen"],[47,17,16721634,"f.crtyd","f.courtyard"],[49,18,11513775,"f.fab"],[40,19,12763842,"dwgs.user","user.drawings"],[41,20,4882372,"cmts.user","user.comments"],[45,21,16721634,"margin"],[44,22,13685453,"edge.cuts"],[1001,23,14737632,"via"],[1000,24,1118481,"hole"],[42,25,5096554,"eco1.user","user.eco1"],[43,26,12890189,"eco2.user","user.eco2"],[32,27,5791108,"b.adhes","b.adhesive"],[33,28,11513775,"f.adhes","f.adhesive"]],E=new Map;for(let[t,e,r,...i]of _){if(t>=0)E.set(t,[e,r]);for(let o of i)E.set(o,[e,r])}function R(t,e="",r=import.meta.url){let i=t.replace(/^\/+/,""),o=e?`#${e}`:"";if(r.startsWith("http://")||r.startsWith("https://"))return new URL(i,r).pathname+o;return["","assets",i].join("/")+o}function C(t){switch(t){case"top":return{yaw:0,pitch:Math.PI*0.499};case"bottom":return{yaw:0,pitch:-Math.PI*0.499};case"front":return{yaw:0,pitch:0};case"right":return{yaw:Math.PI*0.5,pitch:0};case"back":return{yaw:Math.PI,pitch:0};case"left":return{yaw:-Math.PI*0.5,pitch:0};case"iso":case"fit":default:return{yaw:0.6,pitch:0.7}}}var W=`#version 300 es
precision highp float;
out vec2 vUv;
void main() {
  float x = (gl_VertexID & 1) == 0 ? -1.0 : 1.0;
  float y = (gl_VertexID & 2) == 0 ? -1.0 : 1.0;
  vUv = vec2(x * 0.5 + 0.5, 1.0 - (y * 0.5 + 0.5));
  gl_Position = vec4(x, y, 0.0, 1.0);
}
`,G=`#version 300 es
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
`,q=`#version 300 es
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
`,z=`#version 300 es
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
`;function S(t){let e=t/255;return e<=0.04045?e/12.92:Math.pow((e+0.055)/1.055,2.4)}var O=[S(77),S(83),S(94)],K=[S(53),S(58),S(67)],H=[S(245),S(246),S(248)],j=[S(225),S(228),S(233)];function I(t,e,r){let i=t.createShader(e);if(!i)throw Error("createShader failed");if(t.shaderSource(i,r),t.compileShader(i),!t.getShaderParameter(i,t.COMPILE_STATUS)){let o=t.getShaderInfoLog(i)||"shader compile error";throw t.deleteShader(i),Error(o)}return i}function T(t,e,r){let i=I(t,t.VERTEX_SHADER,e),o=I(t,t.FRAGMENT_SHADER,r),n=t.createProgram();if(!n)throw Error("createProgram failed");if(t.attachShader(n,i),t.attachShader(n,o),t.linkProgram(n),t.deleteShader(i),t.deleteShader(o),!t.getProgramParameter(n,t.LINK_STATUS)){let s=t.getProgramInfoLog(n)||"program link error";throw t.deleteProgram(n),Error(s)}return n}function Y(t,e){let r=new Float32Array(16);for(let i=0;i<4;i++)for(let o=0;o<4;o++)r[i*4+o]=t[0+o]*e[i*4+0]+t[4+o]*e[i*4+1]+t[8+o]*e[i*4+2]+t[12+o]*e[i*4+3];return r}function X(t,e,r,i){let o=1/Math.tan(t*0.5),n=1/(r-i),s=new Float32Array(16);return s[0]=o/e,s[5]=o,s[10]=(i+r)*n,s[11]=-1,s[14]=2*i*r*n,s}function V(t){let e=Math.hypot(t[0],t[1],t[2])||1;return[t[0]/e,t[1]/e,t[2]/e]}function N(t,e){return[t[1]*e[2]-t[2]*e[1],t[2]*e[0]-t[0]*e[2],t[0]*e[1]-t[1]*e[0]]}function U(t,e){return t[0]*e[0]+t[1]*e[1]+t[2]*e[2]}class J{canvas;gl=null;bgProg=null;bgVao=null;uBgTop=null;uBgBot=null;prog=null;uMvp=null;uEye=null;uRight=null;uUp=null;uFwd=null;uFade=null;uWireMode=null;uShadeMode=null;worker=null;boardBatch=null;partBatches=[];activeKey="";lastMeshId="";nextJobId=1;latestSolidJobId=0;partsTotal=0;partsDone=0;center=[0,0,0];target=[0,0,0];radius=50;dist=120;yaw=0.6;pitch=0.7;hasFitted=!1;userMoved=!1;lightTheme=!1;wireMode="off";shadeMode="studio";dirty=!1;rafId=0;pointers=new Map;pinchDist=0;resizeObs;cbs;constructor(t,e={}){this.cbs=e,this.canvas=document.createElement("canvas"),this.canvas.className="bp-viewer-canvas",this.canvas.style.width="100%",this.canvas.style.height="100%",this.canvas.style.display="block",this.canvas.style.touchAction="none",t.appendChild(this.canvas);let r=this.canvas.getContext("webgl2",{antialias:!0,alpha:!1,preserveDrawingBuffer:!0});if(r)this.gl=r,this.bgProg=T(r,W,G),this.bgVao=r.createVertexArray(),this.uBgTop=r.getUniformLocation(this.bgProg,"uBgTop"),this.uBgBot=r.getUniformLocation(this.bgProg,"uBgBot"),this.prog=T(r,q,z),this.uMvp=r.getUniformLocation(this.prog,"uMvp"),this.uEye=r.getUniformLocation(this.prog,"uEye"),this.uRight=r.getUniformLocation(this.prog,"uRight"),this.uUp=r.getUniformLocation(this.prog,"uUp"),this.uFwd=r.getUniformLocation(this.prog,"uFwd"),this.uFade=r.getUniformLocation(this.prog,"uFade"),this.uWireMode=r.getUniformLocation(this.prog,"uWireMode"),this.uShadeMode=r.getUniformLocation(this.prog,"uShadeMode"),r.enable(r.DEPTH_TEST),r.blendFunc(r.SRC_ALPHA,r.ONE_MINUS_SRC_ALPHA);else this.cbs.onStatus?.("WebGL2 is unavailable in this browser");try{this.worker=new Worker(R("mesh-worker.js"),{type:"module"}),this.worker.onmessage=(i)=>this.onWorkerMessage(i.data)}catch{this.cbs.onStatus?.("3D worker unavailable")}this.resizeObs=new ResizeObserver(()=>this.scheduleDraw()),this.resizeObs.observe(this.canvas),this.canvas.addEventListener("pointerdown",this.onPointerDown),this.canvas.addEventListener("pointermove",this.onPointerMove),this.canvas.addEventListener("pointerup",this.onPointerUp),this.canvas.addEventListener("pointercancel",this.onPointerUp),this.canvas.addEventListener("wheel",this.onWheel,{passive:!1}),this.canvas.addEventListener("dblclick",this.onDblClick),this.canvas.addEventListener("contextmenu",this.onContextMenu)}keptToken(){return this.activeKey&&this.lastMeshId?`${this.activeKey}	${this.lastMeshId}`:""}setTheme(t){if(this.lightTheme!==t)this.lightTheme=t,this.scheduleDraw()}getWireframe(){return this.wireMode}setWireframe(t){if(this.wireMode!==t)this.wireMode=t,this.scheduleDraw()}cycleWireframe(){let t=this.wireMode==="off"?"overlay":this.wireMode==="overlay"?"only":"off";return this.setWireframe(t),t}getShading(){return this.shadeMode}setShading(t){if(this.shadeMode!==t)this.shadeMode=t,this.scheduleDraw()}cycleShading(){let t=this.shadeMode==="studio"?"clay":this.shadeMode==="clay"?"normals":"studio";return this.setShading(t),t}loadRawMesh(t,e,r,i,o,n){if(!this.gl)return;let s=this.activeKey===t;if(this.activeKey=t,!s)this.hasFitted=!1,this.userMoved=!1;this.clearParts();let h=Math.floor(e.length/9),b=new Uint32Array(h);for(let d=0;d<h;d++){let l=d*12,k=Math.max(0,Math.min(255,Math.round((i[l]??0.7)*255))),v=Math.max(0,Math.min(255,Math.round((i[l+1]??0.7)*255))),B=Math.max(0,Math.min(255,Math.round((i[l+2]??0.7)*255))),L=i[l+3]??1,c=Math.max(0,Math.min(255,Math.round((1-L)*255)));b[d]=(c<<24|k<<16|v<<8|B)>>>0}this.boardBatch=this.uploadBatch(e,r,b,0,this.boardBatch);let g=[o[0],o[1],o[2]],f=Math.max(n,0.001),F=!this.hasFitted||!this.userMoved||this.needsRefit(g,f);if(this.center=g,this.radius=f,F)this.target=[g[0],g[1],g[2]],this.fit();this.cbs.onStatus?.(""),this.scheduleDraw()}needsRefit(t,e){return Math.hypot(t[0]-this.center[0],t[1]-this.center[1],t[2]-this.center[2])>e*0.2||Math.abs(e-this.radius)>e*0.2}handleFrame(t){let e=typeof t.key==="string"?t.key:"";if(!e)return;let r=typeof t.meshEnc==="string"?t.meshEnc:typeof t.enc==="string"?t.enc:void 0;if(t.mesh instanceof Uint8Array&&typeof t.n==="number"&&!t.part){let i=this.activeKey===e;if(this.activeKey=e,!i)this.hasFitted=!1,this.userMoved=!1;let o=t.same instanceof Uint8Array?new Uint8Array(t.same):void 0;if(this.lastMeshId=o&&typeof t.id==="string"?t.id:D(t.mesh),this.clearParts(),!this.boardBatch||!i)this.cbs.onStatus?.("Building 3D model…");let n=new Uint8Array(t.mesh),s=t.faces instanceof Uint8Array?new Uint8Array(t.faces):void 0,h=[n.buffer];if(s)h.push(s.buffer);if(o)h.push(o.buffer);let b=this.nextJobId++;this.latestSolidJobId=b,this.worker?.postMessage({id:b,kind:"solid",key:e,n:t.n,mesh:n,faces:s,same:o,enc:r},h);return}if(t.parts&&typeof t.parts==="object"&&!Array.isArray(t.parts)&&!(t.parts instanceof Uint8Array)){if(this.activeKey&&e!==this.activeKey)return;if(this.activeKey=e,this.clearParts(),this.partsTotal=typeof t.parts.of==="number"?t.parts.of:0,this.partsDone=0,this.partsTotal>0)this.cbs.onStatus?.(`Loading parts 0/${this.partsTotal}…`);this.scheduleDraw();return}if(typeof t.part==="string"&&t.mesh instanceof Uint8Array&&t.at instanceof Uint8Array&&typeof t.n==="number"){if(this.activeKey&&e!==this.activeKey)return;let i=new Uint8Array(t.mesh),o=new Uint8Array(t.at),n=t.faces instanceof Uint8Array?new Uint8Array(t.faces):void 0,s=[i.buffer,o.buffer];if(n)s.push(n.buffer);this.worker?.postMessage({id:this.nextJobId++,kind:"part",key:e,partId:t.part,n:t.n,mesh:i,at:o,faces:n,enc:r,refs:Array.isArray(t.refs)?t.refs:[],done:typeof t.done==="number"?t.done:0},s)}}onWorkerMessage(t){if(t.error){this.cbs.onStatus?.(t.error);return}if(t.key!==this.activeKey||!this.gl)return;if(t.kind==="solid"){if(typeof t.id==="number"&&t.id<this.latestSolidJobId)return;this.boardBatch=t.packed?this.uploadPackedBatch(t.packed,0,this.boardBatch):this.uploadBatch(t.positions,t.normals,t.colors,0,this.boardBatch);let e=[t.center[0],t.center[1],t.center[2]],r=t.radius,i=!this.hasFitted||!this.userMoved||this.needsRefit(e,r);if(this.center=e,this.radius=r,i)this.target=[e[0],e[1],e[2]],this.fit();this.cbs.onStatus?.(""),this.scheduleDraw()}else if(t.kind==="part"){let e=t.packed?this.uploadPackedBatch(t.packed,performance.now(),null):this.uploadBatch(t.positions,t.normals,t.colors,performance.now(),null);if(e)this.partBatches.push(e);if(this.partsDone=t.done||this.partsDone+1,this.partsTotal>0&&this.partsDone<this.partsTotal)this.cbs.onStatus?.(`Loading parts ${this.partsDone}/${this.partsTotal}…`,!0);else this.cbs.onStatus?.("",!0);this.scheduleDraw()}}upsertSubBatch(t,e,r,i,o){let n=this.gl;if(!n||i===0)return this.deleteSubBatch(o),null;let s=o?.vao??n.createVertexArray(),h=o?.posBuf??n.createBuffer(),b=o?.nrmBuf??n.createBuffer(),g=o?.colBuf??n.createBuffer();if(!s||!h||!b||!g)return null;let f=e instanceof Int16Array;return n.bindVertexArray(s),n.bindBuffer(n.ARRAY_BUFFER,h),n.bufferData(n.ARRAY_BUFFER,t,n.STATIC_DRAW),n.enableVertexAttribArray(0),n.vertexAttribPointer(0,3,n.FLOAT,!1,0,0),n.bindBuffer(n.ARRAY_BUFFER,b),n.bufferData(n.ARRAY_BUFFER,e,n.STATIC_DRAW),n.enableVertexAttribArray(1),n.vertexAttribPointer(1,3,f?n.SHORT:n.FLOAT,f,0,0),n.bindBuffer(n.ARRAY_BUFFER,g),n.bufferData(n.ARRAY_BUFFER,r,n.STATIC_DRAW),n.enableVertexAttribArray(2),n.vertexAttribPointer(2,4,n.UNSIGNED_BYTE,!0,0,0),n.bindVertexArray(null),{vao:s,posBuf:h,nrmBuf:b,colBuf:g,vertCount:i}}uploadPackedBatch(t,e,r){if(!this.gl)return null;let i=t.opaque?this.upsertSubBatch(t.opaque.positions,t.opaque.normals,t.opaque.colors,t.opaque.vertCount,r?.opaque??null):(this.deleteSubBatch(r?.opaque??null),null),o=t.translucent?this.upsertSubBatch(t.translucent.positions,t.translucent.normals,t.translucent.colors,t.translucent.vertCount,r?.translucent??null):(this.deleteSubBatch(r?.translucent??null),null);if(!i&&!o)return null;return{opaque:i,translucent:o,fadeStartMs:e}}uploadBatch(t,e,r,i,o=null){if(!this.gl)return null;let n=r.length,s=0,h=0;for(let c=0;c<n;c++)if(r[c]>>>24===0)s++;else h++;if(h===0||s===0){let c=new Uint8Array(n*12);for(let m=0;m<n;m++){let A=r[m],P=255-(A>>>24&255),y=A>>>16&255,p=A>>>8&255,x=A&255,a=m*12;c[a]=y,c[a+1]=p,c[a+2]=x,c[a+3]=P,c[a+4]=y,c[a+5]=p,c[a+6]=x,c[a+7]=P,c[a+8]=y,c[a+9]=p,c[a+10]=x,c[a+11]=P}if(h===0){this.deleteSubBatch(o?.translucent??null);let m=this.upsertSubBatch(t,e,c,n*3,o?.opaque??null);return m?{opaque:m,translucent:null,fadeStartMs:i}:null}else{this.deleteSubBatch(o?.opaque??null);let m=this.upsertSubBatch(t,e,c,n*3,o?.translucent??null);return m?{opaque:null,translucent:m,fadeStartMs:i}:null}}let b=new Float32Array(s*9),g=new Float32Array(s*9),f=new Uint8Array(s*12),F=new Float32Array(h*9),d=new Float32Array(h*9),l=new Uint8Array(h*12),k=0,v=0;for(let c=0;c<n;c++){let m=r[c],A=m>>>24&255,P=255-A,y=m>>>16&255,p=m>>>8&255,x=m&255,a=c*9;if(A===0){let M=k*9;for(let w=0;w<9;w++)b[M+w]=t[a+w],g[M+w]=e[a+w];let u=k*12;f[u]=y,f[u+1]=p,f[u+2]=x,f[u+3]=255,f[u+4]=y,f[u+5]=p,f[u+6]=x,f[u+7]=255,f[u+8]=y,f[u+9]=p,f[u+10]=x,f[u+11]=255,k++}else{let M=v*9;for(let w=0;w<9;w++)F[M+w]=t[a+w],d[M+w]=e[a+w];let u=v*12;l[u]=y,l[u+1]=p,l[u+2]=x,l[u+3]=P,l[u+4]=y,l[u+5]=p,l[u+6]=x,l[u+7]=P,l[u+8]=y,l[u+9]=p,l[u+10]=x,l[u+11]=P,v++}}let B=this.upsertSubBatch(b,g,f,s*3,o?.opaque??null),L=this.upsertSubBatch(F,d,l,h*3,o?.translucent??null);if(!B&&!L)return null;return{opaque:B,translucent:L,fadeStartMs:i}}deleteSubBatch(t){let e=this.gl;if(!e||!t)return;e.deleteVertexArray(t.vao),e.deleteBuffer(t.posBuf),e.deleteBuffer(t.nrmBuf),e.deleteBuffer(t.colBuf)}deleteBatch(t){if(!t)return;this.deleteSubBatch(t.opaque),this.deleteSubBatch(t.translucent)}clearParts(){for(let t of this.partBatches)this.deleteBatch(t);this.partBatches=[]}fit(){this.setView("fit")}setView(t){let e=35*Math.PI/180,r=this.canvas.getBoundingClientRect(),i=r.width>1&&r.height>1?r.width/r.height:1,o=i<1?Math.atan(Math.tan(e*0.5)*i):e*0.5;this.dist=this.radius/Math.sin(o)*1.18,this.target=[this.center[0],this.center[1],this.center[2]];let{yaw:n,pitch:s}=C(t);this.yaw=n,this.pitch=s,this.hasFitted=!0,this.userMoved=!1,this.scheduleDraw()}snapPng(){return this.draw(performance.now()),new Promise((t)=>{this.canvas.toBlob((e)=>t(e),"image/png")})}scheduleDraw(){if(this.dirty)return;this.dirty=!0,this.rafId=requestAnimationFrame((t)=>{if(this.dirty=!1,this.rafId=0,this.draw(t))this.scheduleDraw()})}drawSubBatch(t){if(!t||!this.gl)return;this.gl.bindVertexArray(t.vao),this.gl.drawArrays(this.gl.TRIANGLES,0,t.vertCount)}draw(t){let e=this.gl;if(!e||!this.prog)return!1;let r=this.canvas.getBoundingClientRect(),i=Math.max(1,Math.round(r.width)),o=Math.max(1,Math.round(r.height)),n=Math.min(window.devicePixelRatio||1,2),s=Math.round(i*n),h=Math.round(o*n);if(this.canvas.width!==s||this.canvas.height!==h)this.canvas.width=s,this.canvas.height=h;if(e.viewport(0,0,s,h),!this.boardBatch&&this.partBatches.length===0)return!1;if(e.depthMask(!0),e.clear(e.DEPTH_BUFFER_BIT),this.bgProg&&this.bgVao){e.disable(e.DEPTH_TEST),e.disable(e.BLEND),e.depthMask(!1),e.useProgram(this.bgProg);let a=this.lightTheme?H:O,M=this.lightTheme?j:K;e.uniform3f(this.uBgTop,a[0],a[1],a[2]),e.uniform3f(this.uBgBot,M[0],M[1],M[2]),e.bindVertexArray(this.bgVao),e.drawArrays(e.TRIANGLE_STRIP,0,4),e.bindVertexArray(null)}let b=Math.cos(this.pitch),g=Math.sin(this.pitch),f=Math.cos(this.yaw),F=Math.sin(this.yaw),d=[this.target[0]+this.dist*b*F,this.target[1]-this.dist*b*f,this.target[2]+this.dist*g],l=V([this.target[0]-d[0],this.target[1]-d[1],this.target[2]-d[2]]),k=Math.abs(l[2])>0.99?[0,1,0]:[0,0,1],v=V(N(l,k)),B=N(v,l),L=new Float32Array([v[0],B[0],-l[0],0,v[1],B[1],-l[1],0,v[2],B[2],-l[2],0,-U(v,d),-U(B,d),U(l,d),1]),c=Math.max(0.01,this.dist*0.01),m=Math.max(this.dist*12,this.radius*24),A=X(35*Math.PI/180,s/h,c,m),P=Y(A,L);e.useProgram(this.prog),e.uniformMatrix4fv(this.uMvp,!1,P),e.uniform3f(this.uEye,d[0],d[1],d[2]),e.uniform3f(this.uRight,v[0],v[1],v[2]),e.uniform3f(this.uUp,B[0],B[1],B[2]),e.uniform3f(this.uFwd,l[0],l[1],l[2]),e.uniform1i(this.uWireMode,this.wireMode==="only"?2:this.wireMode==="overlay"?1:0),e.uniform1i(this.uShadeMode,this.shadeMode==="normals"?2:this.shadeMode==="clay"?1:0);let y=!1,p=[],x=[];for(let a of this.partBatches){let M=t-a.fadeStartMs,u=a.fadeStartMs===0?1:Math.min(1,Math.max(0,M/300));if(u<1){if(y=!0,u>0)x.push({batch:a,fade:u})}else p.push(a)}if(e.enable(e.DEPTH_TEST),e.depthMask(!0),e.disable(e.BLEND),e.uniform1f(this.uFade,1),this.boardBatch)this.drawSubBatch(this.boardBatch.opaque);for(let a of p)this.drawSubBatch(a.opaque);if(e.colorMask(!1,!1,!1,!1),e.depthMask(!0),e.depthFunc(e.LESS),e.disable(e.BLEND),e.uniform1f(this.uFade,1),this.boardBatch)this.drawSubBatch(this.boardBatch.translucent);for(let a of p)this.drawSubBatch(a.translucent);if(e.colorMask(!0,!0,!0,!0),e.depthMask(!1),e.depthFunc(e.LEQUAL),e.enable(e.BLEND),this.boardBatch)this.drawSubBatch(this.boardBatch.translucent);for(let a of p)this.drawSubBatch(a.translucent);e.depthFunc(e.LESS);for(let{batch:a,fade:M}of x)e.uniform1f(this.uFade,M),this.drawSubBatch(a.opaque),this.drawSubBatch(a.translucent);return e.depthMask(!0),e.bindVertexArray(null),y}onPointerDown=(t)=>{if(this.canvas.setPointerCapture(t.pointerId),this.pointers.set(t.pointerId,{x:t.clientX,y:t.clientY,button:t.button,shift:t.shiftKey}),this.pointers.size===2){let[e,r]=Array.from(this.pointers.values());this.pinchDist=Math.hypot(r.x-e.x,r.y-e.y)||1}};onPointerMove=(t)=>{let e=this.pointers.get(t.pointerId);if(!e)return;let r=t.clientX-e.x,i=t.clientY-e.y;if(e.x=t.clientX,e.y=t.clientY,this.pointers.size===2){let[o,n]=Array.from(this.pointers.values()),s=Math.hypot(n.x-o.x,n.y-o.y)||1;if(this.pinchDist>0)this.dist=Math.max(Math.min(this.radius*0.015,0.5),Math.min(this.radius*20,this.dist*(this.pinchDist/s)));this.pinchDist=s,this.userMoved=!0,this.cbs.onUserMove?.(),this.scheduleDraw();return}if(e.button===2||e.button===1||e.shift){let o=this.dist*0.0014,n=Math.cos(this.yaw),s=Math.sin(this.yaw);this.target[0]-=r*n*o,this.target[1]-=r*s*o,this.target[2]+=i*o}else this.yaw+=r*0.008,this.pitch=Math.max(-Math.PI*0.49,Math.min(Math.PI*0.49,this.pitch+i*0.008));this.userMoved=!0,this.cbs.onUserMove?.(),this.scheduleDraw()};onPointerUp=(t)=>{if(this.pointers.delete(t.pointerId),this.pointers.size<2)this.pinchDist=0};onWheel=(t)=>{t.preventDefault();let e=t.deltaY<0?0.8620689655172414:1.16;this.dist=Math.max(Math.min(this.radius*0.015,0.5),Math.min(this.radius*20,this.dist*e)),this.userMoved=!0,this.cbs.onUserMove?.(),this.scheduleDraw()};onDblClick=()=>{this.fit()};onContextMenu=(t)=>{t.preventDefault()};destroy(){if(this.rafId)cancelAnimationFrame(this.rafId);if(this.resizeObs.disconnect(),this.canvas.removeEventListener("pointerdown",this.onPointerDown),this.canvas.removeEventListener("pointermove",this.onPointerMove),this.canvas.removeEventListener("pointerup",this.onPointerUp),this.canvas.removeEventListener("pointercancel",this.onPointerUp),this.canvas.removeEventListener("wheel",this.onWheel),this.canvas.removeEventListener("dblclick",this.onDblClick),this.canvas.removeEventListener("contextmenu",this.onContextMenu),this.deleteBatch(this.boardBatch),this.clearParts(),this.gl){if(this.bgVao)this.gl.deleteVertexArray(this.bgVao);if(this.bgProg)this.gl.deleteProgram(this.bgProg);if(this.prog)this.gl.deleteProgram(this.prog);this.gl.getExtension("WEBGL_lose_context")?.loseContext(),this.gl=null}this.worker?.terminate(),this.canvas.width=0,this.canvas.height=0,this.canvas.remove()}}export{J as Solid3DViewer};
