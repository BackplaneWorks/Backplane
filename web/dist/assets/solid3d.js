function D(t){let e=2216829733,n=3421674724;for(let i=0;i<t.length;i++){e=(e^t[i])>>>0;let r=(e&65535)*435,o=(e>>>16)*435+(r>>>16);n=Math.imul(n,435)+(e<<8)+(o>>>16)>>>0,e=((o&65535)<<16|r&65535)>>>0}return n.toString(16).padStart(8,"0")+e.toString(16).padStart(8,"0")}var N=[[48,0,5791108,"b.fab"],[46,1,2550271,"b.crtyd","b.courtyard"],[34,2,49858,"b.paste"],[36,3,15250087,"b.silks","b.silkscreen"],[38,4,196590,"b.mask"],[31,5,5078980,"b.cu"],[6,6,8361568,"in6.cu"],[5,7,14181631,"in5.cu"],[4,8,5887065,"in4.cu"],[3,9,49858,"in3.cu"],[2,10,12714178,"in2.cu"],[1,11,12763648,"in1.cu"],[0,12,13120564,"f.cu"],[-1,13,14198848,"*.cu"],[39,14,14181631,"f.mask"],[35,15,11837594,"f.paste"],[37,16,15920545,"f.silks","f.silkscreen"],[47,17,16721634,"f.crtyd","f.courtyard"],[49,18,11513775,"f.fab"],[40,19,12763842,"dwgs.user","user.drawings"],[41,20,4882372,"cmts.user","user.comments"],[45,21,16721634,"margin"],[44,22,13685453,"edge.cuts"],[1001,23,14737632,"via"],[1000,24,1118481,"hole"],[42,25,5096554,"eco1.user","user.eco1"],[43,26,12890189,"eco2.user","user.eco2"],[32,27,5791108,"b.adhes","b.adhesive"],[33,28,11513775,"f.adhes","f.adhesive"]],U=new Map;for(let[t,e,n,...i]of N){if(t>=0)U.set(t,[e,n]);for(let r of i)U.set(r,[e,n])}function E(t,e="",n=import.meta.url){let i=t.replace(/^\/+/,""),r=e?`#${e}`:"";if(n.startsWith("http://")||n.startsWith("https://"))return new URL(i,n).pathname+r;return["","assets",i].join("/")+r}function R(t){switch(t){case"top":return{yaw:0,pitch:Math.PI*0.499};case"bottom":return{yaw:0,pitch:-Math.PI*0.499};case"front":return{yaw:0,pitch:0};case"right":return{yaw:Math.PI*0.5,pitch:0};case"back":return{yaw:Math.PI,pitch:0};case"left":return{yaw:-Math.PI*0.5,pitch:0};case"iso":case"fit":default:return{yaw:0.6,pitch:0.7}}}var _=`#version 300 es
precision highp float;
out vec2 vUv;
void main() {
  float x = (gl_VertexID & 1) == 0 ? -1.0 : 1.0;
  float y = (gl_VertexID & 2) == 0 ? -1.0 : 1.0;
  vUv = vec2(x * 0.5 + 0.5, 1.0 - (y * 0.5 + 0.5));
  gl_Position = vec4(x, y, 0.0, 1.0);
}
`,W=`#version 300 es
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
`,G=`#version 300 es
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
`;function y(t){let e=t/255;return e<=0.04045?e/12.92:Math.pow((e+0.055)/1.055,2.4)}var q=[y(77),y(83),y(94)],O=[y(53),y(58),y(67)],H=[y(245),y(246),y(248)],K=[y(225),y(228),y(233)];function C(t,e,n){let i=t.createShader(e);if(!i)throw Error("createShader failed");if(t.shaderSource(i,n),t.compileShader(i),!t.getShaderParameter(i,t.COMPILE_STATUS)){let r=t.getShaderInfoLog(i)||"shader compile error";throw t.deleteShader(i),Error(r)}return i}function T(t,e,n){let i=C(t,t.VERTEX_SHADER,e),r=C(t,t.FRAGMENT_SHADER,n),o=t.createProgram();if(!o)throw Error("createProgram failed");if(t.attachShader(o,i),t.attachShader(o,r),t.linkProgram(o),t.deleteShader(i),t.deleteShader(r),!t.getProgramParameter(o,t.LINK_STATUS)){let a=t.getProgramInfoLog(o)||"program link error";throw t.deleteProgram(o),Error(a)}return o}function j(t,e){let n=new Float32Array(16);for(let i=0;i<4;i++)for(let r=0;r<4;r++)n[i*4+r]=t[0+r]*e[i*4+0]+t[4+r]*e[i*4+1]+t[8+r]*e[i*4+2]+t[12+r]*e[i*4+3];return n}function Y(t,e,n,i){let r=1/Math.tan(t*0.5),o=1/(n-i),a=new Float32Array(16);return a[0]=r/e,a[5]=r,a[10]=(i+n)*o,a[11]=-1,a[14]=2*i*n*o,a}function I(t){let e=Math.hypot(t[0],t[1],t[2])||1;return[t[0]/e,t[1]/e,t[2]/e]}function V(t,e){return[t[1]*e[2]-t[2]*e[1],t[2]*e[0]-t[0]*e[2],t[0]*e[1]-t[1]*e[0]]}function F(t,e){return t[0]*e[0]+t[1]*e[1]+t[2]*e[2]}class X{canvas;gl=null;bgProg=null;bgVao=null;uBgTop=null;uBgBot=null;prog=null;uMvp=null;uEye=null;uRight=null;uUp=null;uFwd=null;uFade=null;uWireMode=null;uShadeMode=null;worker=null;boardBatch=null;partBatches=[];activeKey="";lastMeshId="";nextJobId=1;partsTotal=0;partsDone=0;center=[0,0,0];target=[0,0,0];radius=50;dist=120;yaw=0.6;pitch=0.7;lightTheme=!1;wireMode="off";shadeMode="studio";dirty=!1;rafId=0;pointers=new Map;pinchDist=0;resizeObs;cbs;constructor(t,e={}){this.cbs=e,this.canvas=document.createElement("canvas"),this.canvas.className="bp-viewer-canvas",this.canvas.style.width="100%",this.canvas.style.height="100%",this.canvas.style.display="block",this.canvas.style.touchAction="none",t.appendChild(this.canvas);let n=this.canvas.getContext("webgl2",{antialias:!0,alpha:!1,preserveDrawingBuffer:!0});if(n)this.gl=n,this.bgProg=T(n,_,W),this.bgVao=n.createVertexArray(),this.uBgTop=n.getUniformLocation(this.bgProg,"uBgTop"),this.uBgBot=n.getUniformLocation(this.bgProg,"uBgBot"),this.prog=T(n,G,z),this.uMvp=n.getUniformLocation(this.prog,"uMvp"),this.uEye=n.getUniformLocation(this.prog,"uEye"),this.uRight=n.getUniformLocation(this.prog,"uRight"),this.uUp=n.getUniformLocation(this.prog,"uUp"),this.uFwd=n.getUniformLocation(this.prog,"uFwd"),this.uFade=n.getUniformLocation(this.prog,"uFade"),this.uWireMode=n.getUniformLocation(this.prog,"uWireMode"),this.uShadeMode=n.getUniformLocation(this.prog,"uShadeMode"),n.enable(n.DEPTH_TEST),n.blendFunc(n.SRC_ALPHA,n.ONE_MINUS_SRC_ALPHA);else this.cbs.onStatus?.("WebGL2 is unavailable in this browser");try{this.worker=new Worker(E("mesh-worker.js"),{type:"module"}),this.worker.onmessage=(i)=>this.onWorkerMessage(i.data)}catch{this.cbs.onStatus?.("3D worker unavailable")}this.resizeObs=new ResizeObserver(()=>this.scheduleDraw()),this.resizeObs.observe(this.canvas),this.canvas.addEventListener("pointerdown",this.onPointerDown),this.canvas.addEventListener("pointermove",this.onPointerMove),this.canvas.addEventListener("pointerup",this.onPointerUp),this.canvas.addEventListener("pointercancel",this.onPointerUp),this.canvas.addEventListener("wheel",this.onWheel,{passive:!1}),this.canvas.addEventListener("dblclick",this.onDblClick),this.canvas.addEventListener("contextmenu",this.onContextMenu)}keptToken(){return this.activeKey&&this.lastMeshId?`${this.activeKey}	${this.lastMeshId}`:""}setTheme(t){if(this.lightTheme!==t)this.lightTheme=t,this.scheduleDraw()}getWireframe(){return this.wireMode}setWireframe(t){if(this.wireMode!==t)this.wireMode=t,this.scheduleDraw()}cycleWireframe(){let t=this.wireMode==="off"?"overlay":this.wireMode==="overlay"?"only":"off";return this.setWireframe(t),t}getShading(){return this.shadeMode}setShading(t){if(this.shadeMode!==t)this.shadeMode=t,this.scheduleDraw()}cycleShading(){let t=this.shadeMode==="studio"?"clay":this.shadeMode==="clay"?"normals":"studio";return this.setShading(t),t}loadRawMesh(t,e,n,i,r,o){if(!this.gl)return;this.activeKey=t,this.clearParts(),this.deleteBatch(this.boardBatch);let a=Math.floor(e.length/9),b=new Uint32Array(a);for(let p=0;p<a;p++){let h=p*12,P=Math.max(0,Math.min(255,Math.round((i[h]??0.7)*255))),L=Math.max(0,Math.min(255,Math.round((i[h+1]??0.7)*255))),c=Math.max(0,Math.min(255,Math.round((i[h+2]??0.7)*255))),d=i[h+3]??1,k=Math.max(0,Math.min(255,Math.round((1-d)*255)));b[p]=(k<<24|P<<16|L<<8|c)>>>0}this.boardBatch=this.uploadBatch(e,n,b,0),this.center=[r[0],r[1],r[2]],this.target=[r[0],r[1],r[2]],this.radius=Math.max(o,0.001),this.fit(),this.cbs.onStatus?.(""),this.scheduleDraw()}handleFrame(t){let e=typeof t.key==="string"?t.key:"";if(!e)return;if(t.mesh instanceof Uint8Array&&typeof t.n==="number"&&!t.part){this.activeKey=e;let n=t.same instanceof Uint8Array?new Uint8Array(t.same):void 0;this.lastMeshId=typeof t.id==="string"?t.id:D(t.mesh),this.clearParts(),this.cbs.onStatus?.("Building 3D model…");let i=new Uint8Array(t.mesh),r=t.faces instanceof Uint8Array?new Uint8Array(t.faces):void 0,o=[i.buffer];if(r)o.push(r.buffer);if(n)o.push(n.buffer);this.worker?.postMessage({id:this.nextJobId++,kind:"solid",key:e,n:t.n,mesh:i,faces:r,same:n,packed:t.packed===1},o);return}if(t.parts&&typeof t.parts==="object"&&!Array.isArray(t.parts)&&!(t.parts instanceof Uint8Array)){if(this.activeKey&&e!==this.activeKey)return;if(this.activeKey=e,this.clearParts(),this.partsTotal=typeof t.parts.of==="number"?t.parts.of:0,this.partsDone=0,this.partsTotal>0)this.cbs.onStatus?.(`Loading parts 0/${this.partsTotal}…`);this.scheduleDraw();return}if(typeof t.part==="string"&&t.mesh instanceof Uint8Array&&t.at instanceof Uint8Array&&typeof t.n==="number"){if(this.activeKey&&e!==this.activeKey)return;let n=new Uint8Array(t.mesh),i=new Uint8Array(t.at),r=t.faces instanceof Uint8Array?new Uint8Array(t.faces):void 0,o=[n.buffer,i.buffer];if(r)o.push(r.buffer);this.worker?.postMessage({id:this.nextJobId++,kind:"part",key:e,partId:t.part,n:t.n,mesh:n,at:i,faces:r,packed:t.packed===1,refs:Array.isArray(t.refs)?t.refs:[],done:typeof t.done==="number"?t.done:0},o)}}onWorkerMessage(t){if(t.error){this.cbs.onStatus?.(t.error);return}if(t.key!==this.activeKey||!this.gl)return;if(t.kind==="solid")this.deleteBatch(this.boardBatch),this.boardBatch=this.uploadBatch(t.positions,t.normals,t.colors,0),this.center=[t.center[0],t.center[1],t.center[2]],this.target=[t.center[0],t.center[1],t.center[2]],this.radius=t.radius,this.fit(),this.cbs.onStatus?.(""),this.scheduleDraw();else if(t.kind==="part"){let e=this.uploadBatch(t.positions,t.normals,t.colors,performance.now());if(e)this.partBatches.push(e);if(this.partsDone=t.done||this.partsDone+1,this.partsTotal>0&&this.partsDone<this.partsTotal)this.cbs.onStatus?.(`Loading parts ${this.partsDone}/${this.partsTotal}…`,!0);else this.cbs.onStatus?.("",!0);this.scheduleDraw()}}createSubBatch(t,e,n,i){let r=this.gl;if(!r||i===0)return null;let o=r.createVertexArray(),a=r.createBuffer(),b=r.createBuffer(),p=r.createBuffer();if(!o||!a||!b||!p)return null;return r.bindVertexArray(o),r.bindBuffer(r.ARRAY_BUFFER,a),r.bufferData(r.ARRAY_BUFFER,t,r.STATIC_DRAW),r.enableVertexAttribArray(0),r.vertexAttribPointer(0,3,r.FLOAT,!1,0,0),r.bindBuffer(r.ARRAY_BUFFER,b),r.bufferData(r.ARRAY_BUFFER,e,r.STATIC_DRAW),r.enableVertexAttribArray(1),r.vertexAttribPointer(1,3,r.FLOAT,!1,0,0),r.bindBuffer(r.ARRAY_BUFFER,p),r.bufferData(r.ARRAY_BUFFER,n,r.STATIC_DRAW),r.enableVertexAttribArray(2),r.vertexAttribPointer(2,4,r.UNSIGNED_BYTE,!0,0,0),r.bindVertexArray(null),{vao:o,posBuf:a,nrmBuf:b,colBuf:p,vertCount:i}}uploadBatch(t,e,n,i){if(!this.gl)return null;let r=n.length,o=0,a=0;for(let u=0;u<r;u++)if(n[u]>>>24===0)o++;else a++;if(a===0||o===0){let u=new Uint8Array(r*12);for(let A=0;A<r;A++){let S=n[A],v=255-(S>>>24&255),g=S>>>16&255,m=S>>>8&255,M=S&255,s=A*12;u[s]=g,u[s+1]=m,u[s+2]=M,u[s+3]=v,u[s+4]=g,u[s+5]=m,u[s+6]=M,u[s+7]=v,u[s+8]=g,u[s+9]=m,u[s+10]=M,u[s+11]=v}let B=this.createSubBatch(t,e,u,r*3);if(!B)return null;return a===0?{opaque:B,translucent:null,fadeStartMs:i}:{opaque:null,translucent:B,fadeStartMs:i}}let b=new Float32Array(o*9),p=new Float32Array(o*9),h=new Uint8Array(o*12),P=new Float32Array(a*9),L=new Float32Array(a*9),c=new Uint8Array(a*12),d=0,k=0;for(let u=0;u<r;u++){let B=n[u],A=B>>>24&255,S=255-A,v=B>>>16&255,g=B>>>8&255,m=B&255,M=u*9;if(A===0){let s=d*9;for(let f=0;f<9;f++)b[s+f]=t[M+f],p[s+f]=e[M+f];let l=d*12;h[l]=v,h[l+1]=g,h[l+2]=m,h[l+3]=255,h[l+4]=v,h[l+5]=g,h[l+6]=m,h[l+7]=255,h[l+8]=v,h[l+9]=g,h[l+10]=m,h[l+11]=255,d++}else{let s=k*9;for(let f=0;f<9;f++)P[s+f]=t[M+f],L[s+f]=e[M+f];let l=k*12;c[l]=v,c[l+1]=g,c[l+2]=m,c[l+3]=S,c[l+4]=v,c[l+5]=g,c[l+6]=m,c[l+7]=S,c[l+8]=v,c[l+9]=g,c[l+10]=m,c[l+11]=S,k++}}let x=this.createSubBatch(b,p,h,o*3),w=this.createSubBatch(P,L,c,a*3);if(!x&&!w)return null;return{opaque:x,translucent:w,fadeStartMs:i}}deleteSubBatch(t){let e=this.gl;if(!e||!t)return;e.deleteVertexArray(t.vao),e.deleteBuffer(t.posBuf),e.deleteBuffer(t.nrmBuf),e.deleteBuffer(t.colBuf)}deleteBatch(t){if(!t)return;this.deleteSubBatch(t.opaque),this.deleteSubBatch(t.translucent)}clearParts(){for(let t of this.partBatches)this.deleteBatch(t);this.partBatches=[]}fit(){this.setView("fit")}setView(t){let e=35*Math.PI/180,n=this.canvas.getBoundingClientRect(),i=n.width>1&&n.height>1?n.width/n.height:1,r=i<1?Math.atan(Math.tan(e*0.5)*i):e*0.5;this.dist=this.radius/Math.sin(r)*1.18,this.target=[this.center[0],this.center[1],this.center[2]];let{yaw:o,pitch:a}=R(t);this.yaw=o,this.pitch=a,this.scheduleDraw()}snapPng(){return this.draw(performance.now()),new Promise((t)=>{this.canvas.toBlob((e)=>t(e),"image/png")})}scheduleDraw(){if(this.dirty)return;this.dirty=!0,this.rafId=requestAnimationFrame((t)=>{if(this.dirty=!1,this.rafId=0,this.draw(t))this.scheduleDraw()})}drawSubBatch(t){if(!t||!this.gl)return;this.gl.bindVertexArray(t.vao),this.gl.drawArrays(this.gl.TRIANGLES,0,t.vertCount)}draw(t){let e=this.gl;if(!e||!this.prog)return!1;let n=this.canvas.getBoundingClientRect(),i=Math.max(1,Math.round(n.width)),r=Math.max(1,Math.round(n.height)),o=Math.min(window.devicePixelRatio||1,2),a=Math.round(i*o),b=Math.round(r*o);if(this.canvas.width!==a||this.canvas.height!==b)this.canvas.width=a,this.canvas.height=b;if(e.viewport(0,0,a,b),!this.boardBatch&&this.partBatches.length===0)return!1;if(e.depthMask(!0),e.clear(e.DEPTH_BUFFER_BIT),this.bgProg&&this.bgVao){e.disable(e.DEPTH_TEST),e.disable(e.BLEND),e.depthMask(!1),e.useProgram(this.bgProg);let s=this.lightTheme?H:q,l=this.lightTheme?K:O;e.uniform3f(this.uBgTop,s[0],s[1],s[2]),e.uniform3f(this.uBgBot,l[0],l[1],l[2]),e.bindVertexArray(this.bgVao),e.drawArrays(e.TRIANGLE_STRIP,0,4),e.bindVertexArray(null)}let p=Math.cos(this.pitch),h=Math.sin(this.pitch),P=Math.cos(this.yaw),L=Math.sin(this.yaw),c=[this.target[0]+this.dist*p*L,this.target[1]-this.dist*p*P,this.target[2]+this.dist*h],d=I([this.target[0]-c[0],this.target[1]-c[1],this.target[2]-c[2]]),k=Math.abs(d[2])>0.99?[0,1,0]:[0,0,1],x=I(V(d,k)),w=V(x,d),u=new Float32Array([x[0],w[0],-d[0],0,x[1],w[1],-d[1],0,x[2],w[2],-d[2],0,-F(x,c),-F(w,c),F(d,c),1]),B=Math.max(0.01,this.dist*0.01),A=Math.max(this.dist*12,this.radius*24),S=Y(35*Math.PI/180,a/b,B,A),v=j(S,u);e.useProgram(this.prog),e.uniformMatrix4fv(this.uMvp,!1,v),e.uniform3f(this.uEye,c[0],c[1],c[2]),e.uniform3f(this.uRight,x[0],x[1],x[2]),e.uniform3f(this.uUp,w[0],w[1],w[2]),e.uniform3f(this.uFwd,d[0],d[1],d[2]),e.uniform1i(this.uWireMode,this.wireMode==="only"?2:this.wireMode==="overlay"?1:0),e.uniform1i(this.uShadeMode,this.shadeMode==="normals"?2:this.shadeMode==="clay"?1:0);let g=!1,m=[],M=[];for(let s of this.partBatches){let l=t-s.fadeStartMs,f=s.fadeStartMs===0?1:Math.min(1,Math.max(0,l/300));if(f<1){if(g=!0,f>0)M.push({batch:s,fade:f})}else m.push(s)}if(e.enable(e.DEPTH_TEST),e.depthMask(!0),e.disable(e.BLEND),e.uniform1f(this.uFade,1),this.boardBatch)this.drawSubBatch(this.boardBatch.opaque);for(let s of m)this.drawSubBatch(s.opaque);if(e.colorMask(!1,!1,!1,!1),e.depthMask(!0),e.depthFunc(e.LESS),e.disable(e.BLEND),e.uniform1f(this.uFade,1),this.boardBatch)this.drawSubBatch(this.boardBatch.translucent);for(let s of m)this.drawSubBatch(s.translucent);if(e.colorMask(!0,!0,!0,!0),e.depthMask(!1),e.depthFunc(e.LEQUAL),e.enable(e.BLEND),this.boardBatch)this.drawSubBatch(this.boardBatch.translucent);for(let s of m)this.drawSubBatch(s.translucent);e.depthFunc(e.LESS);for(let{batch:s,fade:l}of M)e.uniform1f(this.uFade,l),this.drawSubBatch(s.opaque),this.drawSubBatch(s.translucent);return e.depthMask(!0),e.bindVertexArray(null),g}onPointerDown=(t)=>{if(this.canvas.setPointerCapture(t.pointerId),this.pointers.set(t.pointerId,{x:t.clientX,y:t.clientY,button:t.button,shift:t.shiftKey}),this.pointers.size===2){let[e,n]=Array.from(this.pointers.values());this.pinchDist=Math.hypot(n.x-e.x,n.y-e.y)||1}};onPointerMove=(t)=>{let e=this.pointers.get(t.pointerId);if(!e)return;let n=t.clientX-e.x,i=t.clientY-e.y;if(e.x=t.clientX,e.y=t.clientY,this.pointers.size===2){let[r,o]=Array.from(this.pointers.values()),a=Math.hypot(o.x-r.x,o.y-r.y)||1;if(this.pinchDist>0)this.dist=Math.max(Math.min(this.radius*0.015,0.5),Math.min(this.radius*20,this.dist*(this.pinchDist/a)));this.pinchDist=a,this.cbs.onUserMove?.(),this.scheduleDraw();return}if(e.button===2||e.button===1||e.shift){let r=this.dist*0.0014,o=Math.cos(this.yaw),a=Math.sin(this.yaw);this.target[0]-=n*o*r,this.target[1]-=n*a*r,this.target[2]+=i*r}else this.yaw+=n*0.008,this.pitch=Math.max(-Math.PI*0.49,Math.min(Math.PI*0.49,this.pitch+i*0.008));this.cbs.onUserMove?.(),this.scheduleDraw()};onPointerUp=(t)=>{if(this.pointers.delete(t.pointerId),this.pointers.size<2)this.pinchDist=0};onWheel=(t)=>{t.preventDefault();let e=t.deltaY<0?0.8620689655172414:1.16;this.dist=Math.max(Math.min(this.radius*0.015,0.5),Math.min(this.radius*20,this.dist*e)),this.cbs.onUserMove?.(),this.scheduleDraw()};onDblClick=()=>{this.fit()};onContextMenu=(t)=>{t.preventDefault()};destroy(){if(this.rafId)cancelAnimationFrame(this.rafId);if(this.resizeObs.disconnect(),this.canvas.removeEventListener("pointerdown",this.onPointerDown),this.canvas.removeEventListener("pointermove",this.onPointerMove),this.canvas.removeEventListener("pointerup",this.onPointerUp),this.canvas.removeEventListener("pointercancel",this.onPointerUp),this.canvas.removeEventListener("wheel",this.onWheel),this.canvas.removeEventListener("dblclick",this.onDblClick),this.canvas.removeEventListener("contextmenu",this.onContextMenu),this.deleteBatch(this.boardBatch),this.clearParts(),this.gl){if(this.bgVao)this.gl.deleteVertexArray(this.bgVao);if(this.bgProg)this.gl.deleteProgram(this.bgProg);if(this.prog)this.gl.deleteProgram(this.prog);this.gl.getExtension("WEBGL_lose_context")?.loseContext(),this.gl=null}this.worker?.terminate(),this.canvas.width=0,this.canvas.height=0,this.canvas.remove()}}export{X as Solid3DViewer};
