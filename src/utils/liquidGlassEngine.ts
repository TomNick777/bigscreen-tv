import type { TabId } from "../types";

export interface GlassSurfaceInput {
  /** Center X in GL pixels (bottom-left origin). */
  cx: number;
  /** Center Y in GL pixels (bottom-left origin). */
  cy: number;
  /** Half width in GL pixels. */
  halfW: number;
  /** Half height in GL pixels. */
  halfH: number;
  /** Corner radius in GL pixels. */
  radius: number;
  /** 0 = fixed HUD, 1 = scrollable content panel clipped by contentYBounds. */
  scrollable: boolean;
}

export interface LensTargetInput {
  cx: number;
  cy: number;
  halfW: number;
  halfH: number;
  radius: number;
}

export interface GlassFrameData {
  surfaces: GlassSurfaceInput[];
  lensTarget: LensTargetInput | null;
  contentYBounds: [number, number];
}

const MAX_GLASS = 14;
const BACKDROP_W = 1280;
const BACKDROP_H = 720;

const VS_SOURCE = `#version 300 es
precision highp float;
const vec2 POS[3] = vec2[3](vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
out vec2 vUv;
void main() {
  vec2 p = POS[gl_VertexID];
  vUv = p * 0.5 + 0.5;
  gl_Position = vec4(p, 0.0, 1.0);
}
`;

const BLUR_FS_SOURCE = `#version 300 es
precision highp float;
in vec2 vUv;
out vec4 fragColor;
uniform sampler2D uSrc;
uniform vec2 uDir;
uniform float uSrcLod;
void main() {
  vec4 acc = textureLod(uSrc, vUv, uSrcLod) * 0.2270270270;
  acc += textureLod(uSrc, clamp(vUv + uDir * 1.3846153846, vec2(0.0005), vec2(0.9995)), uSrcLod) * 0.3162162162;
  acc += textureLod(uSrc, clamp(vUv - uDir * 1.3846153846, vec2(0.0005), vec2(0.9995)), uSrcLod) * 0.3162162162;
  acc += textureLod(uSrc, clamp(vUv + uDir * 3.2307692308, vec2(0.0005), vec2(0.9995)), uSrcLod) * 0.0702702703;
  acc += textureLod(uSrc, clamp(vUv - uDir * 3.2307692308, vec2(0.0005), vec2(0.9995)), uSrcLod) * 0.0702702703;
  fragColor = acc;
}
`;

const GLASS_FS_SOURCE = `#version 300 es
precision highp float;

in vec2 vUv;
out vec4 fragColor;

uniform sampler2D uBackdrop;
uniform vec2 uResolution;
uniform float uDpr;

uniform vec4 uGlassRects[${MAX_GLASS}];
uniform float uGlassRadii[${MAX_GLASS}];
uniform float uGlassFlags[${MAX_GLASS}];
uniform int uGlassCount;
uniform vec2 uContentYBounds;

uniform vec4 uLensRect;
uniform float uLensRadius;
uniform float uLensBoost;

uniform vec2 uKeyFillDir;
uniform vec2 uAberrationDir;

float sat(float x) { return clamp(x, 0.0, 1.0); }
vec2 sat(vec2 x) { return clamp(x, 0.0, 1.0); }
vec3 sat(vec3 x) { return clamp(x, 0.0, 1.0); }

float glassProfile(float negD, float invH, float amount) {
  float t = sat(negD * invH);
  float s = sat(sqrt(max(0.0, t * (2.0 - t))));
  return amount * (1.0 - s);
}

float appleGaussCdf(float z) {
  float x = sat(z * 0.25 + 0.5) * 4.0 - 2.0;
  float x2 = x * x;
  float p = 0.002954483;
  p = p * x2 - 0.034454346;
  p = p * x2 + 0.168212891;
  p = p * x2 - 0.560546875;
  return sat(p * x + 0.5);
}

float appleSupercircleCorner(vec2 q, vec2 halfSize, float radius) {
  float r = min(radius, min(halfSize.x, halfSize.y));
  float eff = r * 1.528665;
  vec2 delta = q - halfSize + vec2(eff);
  vec2 p = max(vec2(0.0), delta / max(eff, 1e-4));
  float lenP = length(p);
  float mx = max(p.x, p.y);
  float mn = min(p.x, p.y);
  float ratio = mx > 0.0 ? sat(mn / mx) : 0.0;
  float poly = 3.156009912 - ratio * 0.926054001;
  poly = poly * ratio - 3.641220093;
  poly = poly * ratio + 1.268030047;
  poly = poly * ratio + 0.268530995;
  float denom = 1.0 - ratio * ratio * sat(lenP) * poly;
  float dSuper = lenP + 1.0 - 1.0 / max(denom, 1e-4);
  vec2 circ = max(vec2(0.0), p * 1.528665 - vec2(0.528665));
  float dCirc = length(circ) * 0.654165566 + 0.345834434;
  float k = sat((1.528665 - min(halfSize.x, halfSize.y) / max(r, 1e-4)) * 1.891557217);
  float blend = mix(dSuper, dCirc, k);
  float inside = min(max(q.x - halfSize.x + mix(eff, r, k), q.y - halfSize.y + mix(eff, r, k)), 0.0);
  return inside + eff * (blend - 1.0);
}

float smin(float a, float b, float k) {
  if (k <= 0.001) return min(a, b);
  float h = max(k - abs(a - b), 0.0) / k;
  return min(a, b) - h * h * h * k * (1.0 / 6.0);
}

float radiusToLod(float r) {
  if (r <= 0.05) return 0.0;
  float adj = r < 2.0 ? r * 0.5 + 1.0 : r;
  return max(0.0, log2(max(adj, 1.0)));
}

vec4 sampleSmoothMip(vec2 uv, float blurRadius, vec2 quarterTexel) {
  float lod = radiusToLod(blurRadius);
  if (lod < 0.05) return textureLod(uBackdrop, uv, 0.0);
  vec2 o = lod * quarterTexel * min(lod, 1.0);
  vec4 s = textureLod(uBackdrop, clamp(uv + o, vec2(0.0005), vec2(0.9995)), lod);
  s += textureLod(uBackdrop, clamp(uv + vec2(o.x, -o.y), vec2(0.0005), vec2(0.9995)), lod);
  s += textureLod(uBackdrop, clamp(uv + vec2(-o.x, o.y), vec2(0.0005), vec2(0.9995)), lod);
  s += textureLod(uBackdrop, clamp(uv - o, vec2(0.0005), vec2(0.9995)), lod);
  return s * 0.25;
}

vec3 applyColorMatrix(vec3 c, vec4 m0, vec4 m1, vec4 m2) {
  return vec3(dot(c, m0.rgb) + m0.a, dot(c, m1.rgb) + m1.a, dot(c, m2.rgb) + m2.a);
}

vec3 applyFaceLumaComp(vec3 c, float comp) {
  if (comp <= 0.0) return c;
  float luma = dot(vec3(0.2126, 0.7152, 0.0722), c);
  float scale = sat(1.0 - luma * comp);
  vec3 scaled = c * scale;
  float satBoost = 1.0 + (1.0 - scale) * 0.3;
  return mix(vec3(scale * luma), scaled, satBoost);
}

vec4 aberrateBackdrop(vec2 uv, vec2 offsetUv, float blurRadius, vec2 quarterTexel) {
  vec4 acc = vec4(0.0);
  for (int i = 0; i < 3; i++) {
    float w = 1.0 - float(i) / 3.0;
    vec4 s = sampleSmoothMip(clamp(uv + offsetUv * w, vec2(0.0005), vec2(0.9995)), blurRadius, quarterTexel);
    acc.r += s.r * w;
    acc.g += s.g * (1.0 - w);
    acc.a += s.a;
  }
  for (int i = 0; i < 4; i++) {
    float w = float(i) / 3.0;
    vec4 s = sampleSmoothMip(clamp(uv - offsetUv * w, vec2(0.0005), vec2(0.9995)), blurRadius, quarterTexel);
    acc.g += s.g * (1.0 - w);
    acc.b += s.b * w;
    acc.a += s.a;
  }
  return vec4(acc.r * 0.5, acc.g * (1.0 / 3.0), acc.b * 0.5, acc.a * (1.0 / 7.0));
}

float computeKeyFillHighlight(float d, float fw, vec2 grad, float height, float spread, float amount, float effectOffset) {
  if (height <= 0.0) return 0.0;
  float dEff = d + effectOffset;
  float negD = -dEff;
  if (dEff >= 0.5 * fw || negD >= height + 0.5 * fw) return 0.0;
  float t = sat(negD / height);
  float falloff = mix(t < 1.0 ? 1.0 : 0.0, 1.0 - t, 0.75);
  float innerEdge = sat((dEff + height) / fw + 0.5);
  float outerEdge = sat(negD / fw + 0.5);
  float mask = falloff * innerEdge * outerEdge;
  float dirDot = dot(uKeyFillDir, grad);
  float invSpread = 1.0 / max(1.0 - spread, 1e-6);
  vec2 twoSide = sat((vec2(dirDot, -dirDot) - vec2(spread)) * invSpread) * mask;
  vec2 compressed = twoSide / max(vec2(1.0) + amount * (vec2(1.0) - twoSide), vec2(1e-6));
  return compressed.x + compressed.y;
}

void evalBaseScene(vec2 p, out float outD, out float outFlag) {
  float d = 1e6;
  float fl = 0.0;
  float mergeK = 10.0 * uDpr;
  for (int i = 0; i < ${MAX_GLASS}; i++) {
    if (i >= uGlassCount) break;
    vec4 r = uGlassRects[i];
    if (r.z <= 0.0 || r.w <= 0.0) continue;
    float di = appleSupercircleCorner(abs(p - r.xy), r.zw, uGlassRadii[i]);
    if (uGlassFlags[i] < 0.5 && fl < 0.5 && d < 1e5) {
      float merged = smin(d, di, mergeK);
      if (di < d) fl = uGlassFlags[i];
      d = merged;
    } else if (di < d) {
      d = di;
      fl = uGlassFlags[i];
    }
  }
  outD = d;
  outFlag = fl;
}

vec2 evalBaseGrad(vec2 p) {
  float eps = 0.75;
  float dR, dL, dU, dD, fDummy;
  evalBaseScene(p + vec2(eps, 0.0), dR, fDummy);
  evalBaseScene(p - vec2(eps, 0.0), dL, fDummy);
  evalBaseScene(p + vec2(0.0, eps), dU, fDummy);
  evalBaseScene(p - vec2(0.0, eps), dD, fDummy);
  vec2 g = vec2(dR - dL, dU - dD);
  float l = length(g);
  return l > 1e-5 ? g / l : vec2(0.0, 1.0);
}

float evalLensSdf(vec2 p) {
  if (uLensRect.z <= 0.0 || uLensRect.w <= 0.0) return 1e6;
  return appleSupercircleCorner(abs(p - uLensRect.xy), uLensRect.zw, uLensRadius);
}

vec2 evalLensGrad(vec2 p) {
  float eps = 0.75;
  vec2 g = vec2(
    evalLensSdf(p + vec2(eps, 0.0)) - evalLensSdf(p - vec2(eps, 0.0)),
    evalLensSdf(p + vec2(0.0, eps)) - evalLensSdf(p - vec2(0.0, eps))
  );
  float l = length(g);
  return l > 1e-5 ? g / l : vec2(0.0, 1.0);
}

vec3 runGlassStage(
  vec3 baseCol,
  vec2 px,
  vec2 pxToUv,
  vec2 quarterTexel,
  float d,
  float fw,
  vec2 grad,
  float maskWeight,
  float innerRefract,
  float innerHeight,
  float aberrAmt,
  float blurRadius,
  float faceOpacity,
  vec4 faceCm0,
  vec4 faceCm1,
  vec4 faceCm2,
  float blurFillEnabled,
  float blurFillRadius,
  float blurFillLighten,
  float blurFillDarken,
  float blurFillNormal,
  float edgeBleedOpacity,
  float shadowOpacity,
  float ringShadowOpacity,
  float keyFillBias,
  float dSh,
  float dRing
) {
  float coverage = sat(0.5 - d / fw) * maskWeight;
  vec2 dispVec = grad * pxToUv;

  float highlight = computeKeyFillHighlight(
    d, fw, grad,
    max(2.0, 2.8 * uDpr),
    0.18,
    1.4,
    0.5 * uDpr
  ) * maskWeight;

  float ringShadow = 0.0;
  if (ringShadowOpacity > 0.0 && coverage > 0.0) {
    float ringR = 12.0 * uDpr;
    float ringStroke = 3.5 * uDpr;
    float invR = 1.0 / max(ringR, 1e-6);
    float z0 = dRing * invR * 0.7071;
    float z1 = (dRing + ringStroke) * invR * 0.7071;
    ringShadow = ringShadowOpacity * sat(appleGaussCdf(z0) - appleGaussCdf(z1)) * coverage;
  }

  vec3 outsideColor = baseCol;
  if (coverage < 1.0 && shadowOpacity > 0.0) {
    float shadowR = 26.0 * uDpr;
    float shadowAlpha = shadowOpacity * appleGaussCdf(dSh / max(shadowR, 1e-4)) * maskWeight;
    outsideColor = mix(baseCol, baseCol * vec3(0.06, 0.08, 0.12), shadowAlpha * (1.0 - coverage));
  }

  vec3 glassColor = baseCol;
  if (coverage > 0.0) {
    float negD = -d;
    float innerDisp = glassProfile(negD, 1.0 / max(innerHeight, 1e-4), innerRefract);
    float dRefract = d + innerDisp;
    float blurScale = mix(1.0, 0.25, sat((dRefract + innerHeight) / max(innerHeight, 1.0)));
    float localBlur = blurRadius * blurScale;
    vec2 refrUv = clamp(vUv + innerDisp * dispVec, vec2(0.0005), vec2(0.9995));

    vec3 refracted;
    if (aberrAmt > 0.001) {
      vec2 rotGrad = vec2(
        uAberrationDir.x * grad.x - uAberrationDir.y * grad.y,
        uAberrationDir.y * grad.x + uAberrationDir.x * grad.y
      );
      float aberrHeight = innerHeight * 0.85;
      float aberrMag = glassProfile(negD, 1.0 / max(aberrHeight, 1e-4), aberrAmt);
      if (aberrMag > 0.05) {
        refracted = aberrateBackdrop(refrUv, aberrMag * rotGrad * pxToUv, localBlur, quarterTexel).rgb;
      } else {
        refracted = sampleSmoothMip(refrUv, localBlur, quarterTexel).rgb;
      }
    } else {
      refracted = sampleSmoothMip(refrUv, localBlur, quarterTexel).rgb;
    }

    if (blurFillEnabled > 0.5 && blurFillRadius > 0.2) {
      vec3 blurred = textureLod(uBackdrop, refrUv, radiusToLod(blurFillRadius)).rgb;
      vec3 darkened = min(refracted, blurred);
      vec3 lightened = max(refracted, blurred);
      vec3 blended = darkened * blurFillDarken + lightened * blurFillLighten + refracted * (1.0 - blurFillDarken - blurFillLighten);
      refracted = mix(blended, blurred, blurFillNormal);
    }

    float rimThresh0 = -min(10.0, innerHeight * 0.25);
    float rimBand = sat((d - rimThresh0) / max(-rimThresh0, 1e-4));
    if (rimBand > 0.001) {
      float outerDisp = glassProfile(negD, 1.0 / max(6.0 * uDpr, innerHeight * 0.28), innerRefract * 0.35);
      vec2 outerUv = clamp(vUv - outerDisp * dispVec, vec2(0.0005), vec2(0.9995));
      vec3 outerCol = textureLod(uBackdrop, outerUv, radiusToLod(max(localBlur * 1.4, 3.5 * uDpr))).rgb;
      refracted = mix(refracted, outerCol, rimBand * rimBand * 0.22);
    }

    if (faceOpacity > 0.0) {
      vec3 cAdj = applyFaceLumaComp(refracted, 0.35);
      refracted = mix(refracted, applyColorMatrix(cAdj, faceCm0, faceCm1, faceCm2), faceOpacity);
    }

    if (edgeBleedOpacity > 0.0) {
      float bleedHeight = min(20.0 * uDpr, innerHeight * 0.55);
      float edgeBand = sat((d + bleedHeight) / max(bleedHeight, 1e-4));
      if (edgeBand > 0.001) {
        float bleedDisp = glassProfile(negD, 1.0 / max(bleedHeight, 1e-4), innerRefract * 1.1);
        vec2 bleedUv = clamp(vUv + bleedDisp * dispVec, vec2(0.0005), vec2(0.9995));
        vec3 bleedColor = applyColorMatrix(
          textureLod(uBackdrop, bleedUv, radiusToLod(blurRadius + 5.0 * uDpr)).rgb,
          vec4(0.92, 0.04, 0.04, 0.05),
          vec4(0.03, 0.94, 0.05, 0.06),
          vec4(0.04, 0.05, 0.98, 0.09)
        );
        float luma = sat(dot(refracted, vec3(0.2125, 0.7154, 0.0721)));
        float dTerm = luma * 0.45 + 0.55;
        float w = dTerm * dTerm * edgeBand;
        refracted = mix(refracted, bleedColor, w * w * edgeBleedOpacity);
      }
    }

    glassColor = refracted;
  }

  vec3 col = mix(outsideColor, glassColor, coverage);
  col *= (1.0 - ringShadow);

  if (highlight > 1e-6) {
    if (faceOpacity > 0.0) {
      vec3 rimSrc = applyFaceLumaComp(col, 0.35);
      vec3 rimMat = applyColorMatrix(rimSrc, faceCm0, faceCm1, faceCm2);
      rimMat = keyFillBias < 0.0 ? min(rimMat, col) : max(rimMat, col);
      col = mix(col, rimMat, sat(faceOpacity * highlight));
    }
    vec3 sCurve = vec3(3.0) - 2.0 * sat(col);
    col = col * (vec3(1.0) + keyFillBias * highlight * sCurve);
    col += vec3(0.18 * max(keyFillBias, 0.0) * highlight);
  }

  return col;
}

void main() {
  vec2 px = vUv * uResolution;
  vec2 pxToUv = 1.0 / uResolution;
  vec2 quarterTexel = 0.25 * pxToUv;

  vec3 col = textureLod(uBackdrop, vUv, 0.0).rgb;

  // Stage A: Base DOM-synced Glass Surfaces (Panels, Dock, Status Badges, Modals)
  float dBase, flagBase;
  evalBaseScene(px, dBase, flagBase);
  float fwBase = max(fwidth(dBase), 1e-4);

  if (uGlassCount > 0 && dBase < 80.0 * uDpr) {
    vec2 gradBase = evalBaseGrad(px);
    float dSh, dRing, fDummy;
    evalBaseScene(px + vec2(0.0, 12.0 * uDpr), dSh, fDummy);
    evalBaseScene(px + vec2(0.0, 3.0 * uDpr), dRing, fDummy);

    float clipMask = 1.0;
    if (flagBase > 0.5) {
      float fadePx = 22.0 * uDpr;
      clipMask = smoothstep(uContentYBounds.x, uContentYBounds.x + fadePx, px.y)
               * smoothstep(uContentYBounds.y, uContentYBounds.y - fadePx, px.y);
    }

    if (clipMask > 0.001) {
      col = runGlassStage(
        col, px, pxToUv, quarterTexel,
        dBase, fwBase, gradBase, clipMask,
        36.0 * uDpr,     // innerRefract
        30.0 * uDpr,     // innerHeight
        11.0 * uDpr,     // aberrAmt
        3.6 * uDpr,      // blurRadius (dark-frosted readability)
        0.50,            // faceOpacity
        vec4(0.58, 0.04, 0.04, 0.025),
        vec4(0.03, 0.60, 0.05, 0.032),
        vec4(0.04, 0.06, 0.68, 0.048),
        1.0,             // blurFillEnabled
        8.5 * uDpr,      // blurFillRadius
        0.10,            // blurFillLighten
        0.26,            // blurFillDarken
        0.18,            // blurFillNormal
        0.48,            // edgeBleedOpacity
        0.45,            // shadowOpacity
        0.26,            // ringShadowOpacity
        0.74,            // keyFillBias
        dSh, dRing
      );
    }
  }

  // Stage B: Raised Spring-Animated Active Nav Pill Lens
  float dLens = evalLensSdf(px);
  float fwLens = max(fwidth(dLens), 1e-4);
  if (uLensRect.z > 0.0 && dLens < 48.0 * uDpr) {
    vec2 gradLens = evalLensGrad(px);
    float dShLens = evalLensSdf(px + vec2(0.0, 8.0 * uDpr));
    float dRingLens = evalLensSdf(px + vec2(0.0, 2.5 * uDpr));

    col = runGlassStage(
      col, px, pxToUv, quarterTexel,
      dLens, fwLens, gradLens, 1.0,
      48.0 * uDpr * uLensBoost, // innerRefract with velocity boost
      34.0 * uDpr,              // innerHeight
      18.0 * uDpr * uLensBoost, // chromatic dispersion
      1.1 * uDpr,               // crisper clear-lens blur
      0.22,                     // lighter translucent face
      vec4(0.86, 0.06, 0.06, 0.08),
      vec4(0.05, 0.88, 0.08, 0.10),
      vec4(0.06, 0.08, 0.96, 0.15),
      0.0, 0.0, 0.0, 0.0, 0.0,  // clear preset: blurFill off
      0.72,                     // edgeBleedOpacity
      0.32,                     // shadowOpacity
      0.16,                     // ringShadowOpacity
      1.05,                     // bright specular rim
      dShLens, dRingLens
    );
  }

  fragColor = vec4(sat(col), 1.0);
}
`;

function compileShader(gl: WebGL2RenderingContext, type: number, src: string): WebGLShader {
  const sh = gl.createShader(type);
  if (!sh) throw new Error("Failed to create WebGL2 shader");
  gl.shaderSource(sh, src);
  gl.compileShader(sh);
  if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
    const info = gl.getShaderInfoLog(sh) ?? "Unknown shader error";
    gl.deleteShader(sh);
    throw new Error(`Shader compile error: ${info}`);
  }
  return sh;
}

function createProgram(gl: WebGL2RenderingContext, vsSrc: string, fsSrc: string): WebGLProgram {
  const vs = compileShader(gl, gl.VERTEX_SHADER, vsSrc);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fsSrc);
  const prog = gl.createProgram();
  if (!prog) throw new Error("Failed to create WebGL2 program");
  gl.attachShader(prog, vs);
  gl.attachShader(prog, fs);
  gl.linkProgram(prog);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    const info = gl.getProgramInfoLog(prog) ?? "Unknown link error";
    gl.deleteProgram(prog);
    throw new Error(`Program link error: ${info}`);
  }
  return prog;
}

const TAB_PALETTES: Record<TabId, { a: string; b: string; c: string }> = {
  home: { a: "rgba(56, 189, 248, 0.42)", b: "rgba(99, 102, 241, 0.36)", c: "rgba(236, 72, 153, 0.24)" },
  games: { a: "rgba(34, 211, 238, 0.44)", b: "rgba(16, 185, 129, 0.30)", c: "rgba(59, 130, 246, 0.32)" },
  streaming: { a: "rgba(96, 165, 250, 0.45)", b: "rgba(139, 92, 246, 0.36)", c: "rgba(14, 165, 233, 0.28)" },
  media: { a: "rgba(244, 114, 182, 0.34)", b: "rgba(139, 92, 246, 0.38)", c: "rgba(56, 189, 248, 0.30)" },
  video: { a: "rgba(251, 113, 133, 0.34)", b: "rgba(59, 130, 246, 0.36)", c: "rgba(168, 85, 247, 0.28)" },
  settings: { a: "rgba(59, 130, 246, 0.38)", b: "rgba(45, 212, 191, 0.30)", c: "rgba(99, 102, 241, 0.34)" },
};

export class LiquidGlassEngine {
  private gl: WebGL2RenderingContext | null = null;
  private vao: WebGLVertexArrayObject | null = null;
  private blurProg: WebGLProgram | null = null;
  private glassProg: WebGLProgram | null = null;
  private backdropTex: WebGLTexture | null = null;
  private tempBlurTex: WebGLTexture | null = null;
  private blurFbo: WebGLFramebuffer | null = null;
  private tempBlurW = 0;
  private tempBlurH = 0;

  private backdropCanvas: HTMLCanvasElement;
  private backdropCtx: CanvasRenderingContext2D | null;
  private currentBackdropUrl: string | null = null;
  private currentTab: TabId = "home";
  private loadedImg: HTMLImageElement | null = null;
  private loadSeq = 0;

  private rafId = 0;
  private lastTime = 0;
  private destroyed = false;

  // Spring state for active nav pill lens (cx, cy, halfW, halfH) in CSS px
  private lensPos = { cx: 0, cy: 0, halfW: 0, halfH: 0, radius: 22 };
  private lensVel = { cx: 0, cy: 0, halfW: 0, halfH: 0 };
  private lensInitialized = false;

  // Uniform locations
  private blurLocs: Record<string, WebGLUniformLocation | null> = {};
  private glassLocs: Record<string, WebGLUniformLocation | null> = {};

  private readonly getFrameData: () => GlassFrameData;

  constructor(canvas: HTMLCanvasElement, getFrameData: () => GlassFrameData) {
    this.getFrameData = getFrameData;
    this.backdropCanvas = document.createElement("canvas");
    this.backdropCanvas.width = BACKDROP_W;
    this.backdropCanvas.height = BACKDROP_H;
    this.backdropCtx = this.backdropCanvas.getContext("2d");

    const gl = canvas.getContext("webgl2", {
      alpha: false,
      antialias: false,
      depth: false,
      stencil: false,
      powerPreference: "high-performance",
    });
    if (!gl) return;
    this.gl = gl;

    try {
      this.vao = gl.createVertexArray();
      gl.bindVertexArray(this.vao);

      this.blurProg = createProgram(gl, VS_SOURCE, BLUR_FS_SOURCE);
      this.glassProg = createProgram(gl, VS_SOURCE, GLASS_FS_SOURCE);

      this.blurLocs = {
        uSrc: gl.getUniformLocation(this.blurProg, "uSrc"),
        uDir: gl.getUniformLocation(this.blurProg, "uDir"),
        uSrcLod: gl.getUniformLocation(this.blurProg, "uSrcLod"),
      };

      const glassUniformNames = [
        "uBackdrop",
        "uResolution",
        "uDpr",
        "uGlassRects[0]",
        "uGlassRadii[0]",
        "uGlassFlags[0]",
        "uGlassCount",
        "uContentYBounds",
        "uLensRect",
        "uLensRadius",
        "uLensBoost",
        "uKeyFillDir",
        "uAberrationDir",
      ];
      for (const name of glassUniformNames) {
        this.glassLocs[name] = gl.getUniformLocation(this.glassProg, name);
      }

      this.backdropTex = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, this.backdropTex);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);

      this.tempBlurTex = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, this.tempBlurTex);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);

      this.blurFbo = gl.createFramebuffer();

      this.renderAmbientBackdrop();
      this.uploadBackdropTexture();

      this.lastTime = performance.now();
      this.rafId = requestAnimationFrame(this.tick);
    } catch (err) {
      console.warn("LiquidGlassEngine initialization failed:", err);
      this.destroy();
    }
  }

  public setBackdrop(url: string | null, tab: TabId): void {
    const urlChanged = url !== this.currentBackdropUrl;
    const tabChanged = tab !== this.currentTab;
    if (!urlChanged && !tabChanged) return;

    this.currentBackdropUrl = url;
    this.currentTab = tab;

    if (!url) {
      this.loadedImg = null;
      this.loadSeq++;
      this.renderAmbientBackdrop();
      this.uploadBackdropTexture();
      return;
    }

    if (urlChanged) {
      const seq = ++this.loadSeq;
      const img = new Image();
      img.crossOrigin = "anonymous";
      img.onload = () => {
        if (this.destroyed || seq !== this.loadSeq) return;
        this.loadedImg = img;
        this.renderAmbientBackdrop();
        this.uploadBackdropTexture();
      };
      img.onerror = () => {
        if (this.destroyed || seq !== this.loadSeq) return;
        this.loadedImg = null;
        this.renderAmbientBackdrop();
        this.uploadBackdropTexture();
      };
      img.src = url;
    } else if (!this.loadedImg) {
      this.renderAmbientBackdrop();
      this.uploadBackdropTexture();
    }
  }

  private renderAmbientBackdrop(): void {
    const ctx = this.backdropCtx;
    if (!ctx) return;

    const w = BACKDROP_W;
    const h = BACKDROP_H;
    const pal = TAB_PALETTES[this.currentTab] ?? TAB_PALETTES.home;

    // Deep midnight base
    const baseGrad = ctx.createLinearGradient(0, 0, w, h);
    baseGrad.addColorStop(0, "#070b14");
    baseGrad.addColorStop(0.55, "#0b1222");
    baseGrad.addColorStop(1, "#060911");
    ctx.fillStyle = baseGrad;
    ctx.fillRect(0, 0, w, h);

    if (this.loadedImg) {
      const iw = this.loadedImg.naturalWidth || w;
      const ih = this.loadedImg.naturalHeight || h;
      const scale = Math.max(w / iw, h / ih);
      const dw = iw * scale;
      const dh = ih * scale;
      ctx.save();
      ctx.globalAlpha = 0.52;
      ctx.drawImage(this.loadedImg, (w - dw) * 0.5, (h - dh) * 0.5, dw, dh);
      ctx.restore();

      const vig = ctx.createLinearGradient(0, 0, 0, h);
      vig.addColorStop(0, "rgba(7, 11, 20, 0.52)");
      vig.addColorStop(0.45, "rgba(7, 11, 20, 0.36)");
      vig.addColorStop(1, "rgba(6, 9, 17, 0.88)");
      ctx.fillStyle = vig;
      ctx.fillRect(0, 0, w, h);
    }

    // Luminous aurora orbs for rich refraction & chromatic dispersion
    const drawOrb = (cx: number, cy: number, r: number, color: string) => {
      const g = ctx.createRadialGradient(cx, cy, 0, cx, cy, r);
      g.addColorStop(0, color);
      g.addColorStop(0.5, color.replace(/[\d.]+\)$/, "0.14)"));
      g.addColorStop(1, "rgba(0, 0, 0, 0)");
      ctx.fillStyle = g;
      ctx.fillRect(0, 0, w, h);
    };

    ctx.save();
    ctx.globalCompositeOperation = "screen";
    drawOrb(w * 0.18, h * 0.14, w * 0.46, pal.a);
    drawOrb(w * 0.78, h * 0.24, w * 0.44, pal.b);
    drawOrb(w * 0.48, h * 0.82, w * 0.48, pal.c);

    // Crisp diagonal specular ribbons so bevel refraction visibly bends light
    ctx.strokeStyle = "rgba(186, 230, 253, 0.11)";
    ctx.lineWidth = 2.5;
    for (let i = 0; i < 4; i++) {
      const yOff = 110 + i * 145;
      ctx.beginPath();
      ctx.moveTo(-80, yOff);
      ctx.bezierCurveTo(w * 0.32, yOff - 90, w * 0.68, yOff + 85, w + 80, yOff - 30);
      ctx.stroke();
    }
    ctx.restore();
  }

  private uploadBackdropTexture(): void {
    const gl = this.gl;
    if (!gl || !this.backdropTex) return;

    try {
      gl.bindTexture(gl.TEXTURE_2D, this.backdropTex);
      gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, 1);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, this.backdropCanvas);
      gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, 0);
      this.buildGaussianMipPyramid(BACKDROP_W, BACKDROP_H);
    } catch (err) {
      // Fallback if CORS-tainted image somehow slipped into canvas
      console.warn("Backdrop upload failed, falling back to procedural backdrop:", err);
      this.loadedImg = null;
      this.renderAmbientBackdrop();
      gl.bindTexture(gl.TEXTURE_2D, this.backdropTex);
      gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, 1);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, this.backdropCanvas);
      gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, 0);
      this.buildGaussianMipPyramid(BACKDROP_W, BACKDROP_H);
    }
  }

  private buildGaussianMipPyramid(w: number, h: number): void {
    const gl = this.gl;
    if (!gl || !this.backdropTex || !this.tempBlurTex || !this.blurFbo || !this.blurProg) return;

    gl.bindTexture(gl.TEXTURE_2D, this.backdropTex);
    gl.generateMipmap(gl.TEXTURE_2D);

    const maxLevels = Math.min(7, Math.floor(Math.log2(Math.max(w, h))) + 1);
    gl.useProgram(this.blurProg);
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.blurFbo);

    for (let L = 1; L < maxLevels; L++) {
      const mw = Math.max(1, w >> L);
      const mh = Math.max(1, h >> L);
      const pw = Math.max(1, w >> (L - 1));
      const ph = Math.max(1, h >> (L - 1));

      if (this.tempBlurW !== mw || this.tempBlurH !== mh) {
        gl.bindTexture(gl.TEXTURE_2D, this.tempBlurTex);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, mw, mh, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
        this.tempBlurW = mw;
        this.tempBlurH = mh;
      }

      // Pass 1: Horizontal blur from backdropTex (LOD L-1) -> tempBlurTex (level 0)
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, this.tempBlurTex, 0);
      gl.viewport(0, 0, mw, mh);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, this.backdropTex);
      gl.uniform1i(this.blurLocs.uSrc, 0);
      gl.uniform1f(this.blurLocs.uSrcLod, L - 1);
      gl.uniform2f(this.blurLocs.uDir, 1.0 / pw, 0.0);
      gl.drawArrays(gl.TRIANGLES, 0, 3);

      // Pass 2: Vertical blur from tempBlurTex (LOD 0) -> backdropTex (mip level L)
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, this.backdropTex, L);
      gl.viewport(0, 0, mw, mh);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, this.tempBlurTex);
      gl.uniform1i(this.blurLocs.uSrc, 0);
      gl.uniform1f(this.blurLocs.uSrcLod, 0.0);
      gl.uniform2f(this.blurLocs.uDir, 0.0, 1.0 / mh);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    }

    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.bindTexture(gl.TEXTURE_2D, null);
  }

  private stepLensSpring(target: LensTargetInput | null, dt: number): { boost: number } {
    if (!target) {
      this.lensInitialized = false;
      this.lensPos.halfW = 0;
      this.lensPos.halfH = 0;
      return { boost: 1.0 };
    }

    if (!this.lensInitialized) {
      this.lensPos = { ...target };
      this.lensVel = { cx: 0, cy: 0, halfW: 0, halfH: 0 };
      this.lensInitialized = true;
      return { boost: 1.0 };
    }

    const stiffness = 170;
    const damping = 18;
    const clampedDt = Math.min(dt, 0.05);

    const stepField = (key: "cx" | "cy" | "halfW" | "halfH") => {
      const disp = this.lensPos[key] - target[key];
      const accel = -stiffness * disp - damping * this.lensVel[key];
      this.lensVel[key] += accel * clampedDt;
      this.lensPos[key] += this.lensVel[key] * clampedDt;
    };

    stepField("cx");
    stepField("cy");
    stepField("halfW");
    stepField("halfH");
    this.lensPos.radius = target.radius;

    const speed = Math.hypot(this.lensVel.cx, this.lensVel.cy);
    const boost = Math.min(1.35, Math.max(1.0, 1.0 + speed * 0.00025));
    return { boost };
  }

  private tick = (now: number): void => {
    if (this.destroyed) return;
    const gl = this.gl;
    if (!gl || !this.glassProg || !this.backdropTex) return;

    const dt = (now - this.lastTime) / 1000;
    this.lastTime = now;

    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const cssW = window.innerWidth;
    const cssH = window.innerHeight;
    const glW = Math.max(1, Math.round(cssW * dpr));
    const glH = Math.max(1, Math.round(cssH * dpr));

    const canvas = gl.canvas as HTMLCanvasElement;
    if (canvas.width !== glW || canvas.height !== glH) {
      canvas.width = glW;
      canvas.height = glH;
    }

    const frame = this.getFrameData();
    const { boost } = this.stepLensSpring(frame.lensTarget, dt);

    // Squash & stretch on spring velocity
    const vx = Math.abs(this.lensVel.cx);
    const vy = Math.abs(this.lensVel.cy);
    const stretchX = Math.min(1.14, Math.max(0.92, 1 + vx * 0.00018 - vy * 0.00008));
    const stretchY = Math.min(1.14, Math.max(0.92, 1 + vy * 0.00018 - vx * 0.00008));

    const rects = new Float32Array(MAX_GLASS * 4);
    const radii = new Float32Array(MAX_GLASS);
    const flags = new Float32Array(MAX_GLASS);
    const count = Math.min(MAX_GLASS, frame.surfaces.length);

    for (let i = 0; i < count; i++) {
      const s = frame.surfaces[i];
      rects[i * 4 + 0] = s.cx;
      rects[i * 4 + 1] = s.cy;
      rects[i * 4 + 2] = s.halfW;
      rects[i * 4 + 3] = s.halfH;
      radii[i] = s.radius;
      flags[i] = s.scrollable ? 1.0 : 0.0;
    }

    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, glW, glH);
    gl.useProgram(this.glassProg);

    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.backdropTex);
    gl.uniform1i(this.glassLocs.uBackdrop, 0);
    gl.uniform2f(this.glassLocs.uResolution, glW, glH);
    gl.uniform1f(this.glassLocs.uDpr, dpr);

    gl.uniform4fv(this.glassLocs["uGlassRects[0]"], rects);
    gl.uniform1fv(this.glassLocs["uGlassRadii[0]"], radii);
    gl.uniform1fv(this.glassLocs["uGlassFlags[0]"], flags);
    gl.uniform1i(this.glassLocs.uGlassCount, count);
    gl.uniform2f(this.glassLocs.uContentYBounds, frame.contentYBounds[0], frame.contentYBounds[1]);

    gl.uniform4f(
      this.glassLocs.uLensRect,
      this.lensPos.cx,
      this.lensPos.cy,
      this.lensPos.halfW * stretchX,
      this.lensPos.halfH * stretchY
    );
    gl.uniform1f(this.glassLocs.uLensRadius, this.lensPos.radius);
    gl.uniform1f(this.glassLocs.uLensBoost, boost);

    const keyAngle = -0.68 + Math.sin(now * 0.00035) * 0.14;
    gl.uniform2f(this.glassLocs.uKeyFillDir, Math.cos(keyAngle), Math.sin(keyAngle));
    gl.uniform2f(this.glassLocs.uAberrationDir, 0.9659, 0.2588);

    gl.drawArrays(gl.TRIANGLES, 0, 3);

    this.rafId = requestAnimationFrame(this.tick);
  };

  public destroy(): void {
    if (this.destroyed) return;
    this.destroyed = true;
    if (this.rafId) cancelAnimationFrame(this.rafId);

    const gl = this.gl;
    if (gl) {
      if (this.backdropTex) gl.deleteTexture(this.backdropTex);
      if (this.tempBlurTex) gl.deleteTexture(this.tempBlurTex);
      if (this.blurFbo) gl.deleteFramebuffer(this.blurFbo);
      if (this.blurProg) gl.deleteProgram(this.blurProg);
      if (this.glassProg) gl.deleteProgram(this.glassProg);
      if (this.vao) gl.deleteVertexArray(this.vao);
    }

    this.gl = null;
    this.backdropTex = null;
    this.tempBlurTex = null;
    this.blurFbo = null;
    this.blurProg = null;
    this.glassProg = null;
    this.vao = null;
  }
}
