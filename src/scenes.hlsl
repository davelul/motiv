// De innebygde motivene og været. Hvert er én funksjon av plass og tid.
// air: regn, snø, tåke (0..1) og vind (-1..1, positiv blåser mot høyre). flash: lynglimt.
// drift.x: hvor langt vinden har blåst til nå, så retningen kan snu uten hopp.
cbuffer M : register(b0) { float2 size; float t; float flash; float4 air; float4 drift; };

#define C(r, g, b) (float3(r, g, b) / 255.0)

void vs(uint id : SV_VertexID, out float4 p : SV_Position, out float2 uv : TEXCOORD0) {
    uv = float2((id << 1) & 2, id & 2);
    p = float4(uv.x * 2 - 1, 1 - uv.y * 2, 0, 1);
}

float h11(float p) {
    p = frac(p * 0.1031);
    p *= p + 33.33;
    p *= p + p;
    return frac(p);
}
float h21(float2 p) {
    float3 q = frac(p.xyx * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return frac((q.x + q.y) * q.z);
}
float n1(float x) {
    float i = floor(x), f = x - i;
    f = f * f * (3 - 2 * f);
    return lerp(h11(i), h11(i + 1), f);
}
float n2(float2 p) {
    float2 i = floor(p), f = p - i;
    f = f * f * (3 - 2 * f);
    return lerp(lerp(h21(i), h21(i + float2(1, 0)), f.x), lerp(h21(i + float2(0, 1)), h21(i + float2(1, 1)), f.x), f.y);
}
float fbm(float2 p) {
    return n2(p) * 0.53 + n2(p * 2.03 + 17.1) * 0.27 + n2(p * 4.1 + 41.7) * 0.13 + n2(p * 8.3 + 73.3) * 0.07;
}
// Myk kant på én piksel. `d` er avstand inn i formen, målt i skjermhøyder.
float edge(float d) { return saturate(d * size.y + 0.5); }
float box(float2 p, float2 b, float r) {
    float2 q = abs(p) - b + r;
    return length(max(q, 0)) + min(max(q.x, q.y), 0) - r;
}
float haze(float2 p) { return n2(p) * 0.68 + n2(p * 2.6 + 17.1) * 0.32; }
// På høykant trekkes det viktigste inn mot midten.
float narrow() { return saturate(size.x / size.y / 1.4); }
float2 place(float2 uv) { return float2((uv.x - 0.5) * size.x / size.y, uv.y); }
// Litt fast korn hindrer striper i jevne overganger.
float4 done(float3 c, float4 px) { return float4(saturate(c + (h21(px.xy) - 0.5) / 128), 1); }

// ---- Motiv: rammer i rammer, med lyset innerst ----

float3 heat(float k) {
    float3 c = lerp(C(36, 11, 16), C(95, 20, 32), saturate(k * 4));
    c = lerp(c, C(194, 54, 69), saturate(k * 4 - 1));
    c = lerp(c, C(240, 122, 69), saturate(k * 4 - 2));
    return lerp(c, C(255, 222, 158), saturate(k * 4 - 3));
}

float4 frames(float4 px : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float a = size.x / size.y;
    float2 p = (uv - 0.5) * float2(a, 1);
    float2 f = float2(0.20 * sin(t * 0.13), 0.10 * sin(t * 0.097 + 1.3));
    float3 c = C(24, 8, 12);
    for (int i = 0; i < 9; i++) {
        float k = i / 8.0;
        float s = 1 - k;
        float2 b = lerp(float2(0.13, 0.075), float2(a * 0.58, 0.56), s * s * 0.45 + s * 0.55);
        float d = -box(p - f * k * (2 - k), b, lerp(0.028, 0.11, s));
        float3 col = heat(k * 0.94 + 0.06 * sin(t * 0.6 - i * 0.7));
        // Rammen utenfor kaster skygge inn på den innenfor.
        col *= 1 - lerp(0.20, 0.36, s) * exp(-max(d, 0) * lerp(95, 28, s));
        c = lerp(c, col, edge(d));
        c += heat(k) * 0.085 * (1 - edge(d)) * exp(min(d, 0) * 26) * k;
    }
    return done(c, px);
}

// ---- Kveldshav ----

float4 sea(float4 px : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float2 p = place(uv);
    float2 s = float2(0.26 * narrow() * narrow(), 0.385);
    float r = length(p - s);
    float3 c = lerp(C(74, 22, 46), C(196, 62, 72), saturate(p.y * 3.6));
    c = lerp(c, C(255, 176, 96), saturate(p.y * 3.4 - 0.55));
    // Tynne skyer som siger forbi
    float cl = fbm(float2(p.x * 1.6 + t * 0.012, p.y * 9 - t * 0.004));
    c = lerp(c, C(255, 205, 150), smoothstep(0.52, 0.80, cl) * 0.42 * smoothstep(0.02, 0.22, p.y));
    c += C(255, 150, 90) * 0.50 * exp(-r * 4.2);
    c = lerp(c, C(255, 240, 205), edge(0.105 - r));
    for (int i = 0; i < 7; i++) {
        float k = i / 6.0;
        float amp = 0.0035 + 0.0125 * k;
        float w = lerp(24, 5.0, sqrt(k));
        float v = t * lerp(0.35, 0.62, k);
        float y = 0.415 + 0.105 * i * (0.62 + 0.38 * k);
        y += amp * (sin(p.x * w + v + i * 1.9) + 0.6 * sin(p.x * w * 1.83 - v * 0.7 + i * 4.1) + 0.35 * sin(p.x * w * 3.1 + v * 1.3 + i));
        float d = p.y - y;
        float3 deep = lerp(C(150, 58, 84), C(22, 52, 72), saturate(k * 1.9));
        deep = lerp(deep, C(9, 24, 36), saturate(k * 1.9 - 0.9));
        // Lyset fra solen bryter i toppen av bølgene.
        float path = exp(-abs(p.x - s.x) * lerp(9, 2.2, k));
        float3 col = deep + C(255, 150, 90) * exp(-max(d, 0) * lerp(120, 34, k)) * (0.10 + 0.42 * path) * (1 - 0.55 * k);
        float g = n2(float2(p.x * lerp(60, 20, k) + i * 7, d * lerp(420, 120, k) - t * 0.9));
        col += C(255, 190, 120) * smoothstep(0.80, 0.94, g) * path * 0.55 * (1 - 0.5 * k);
        c = lerp(c, col, edge(d));
    }
    return done(c, px);
}

// ---- Regn over byen ----

float3 lights(float2 p, float scale, float seed, float blur) {
    float3 c = 0;
    float2 q = p * scale;
    float2 id = floor(q);
    // Et lys når bare inn i nabocellen på sin egen side, så fire celler holder.
    float2 side = step(0.5, q - id) * 2 - 1;
    for (int y = 0; y <= 1; y++) {
        for (int x = 0; x <= 1; x++) {
            float2 g = id + side * float2(x, y);
            float a = h21(g + seed), b = h21(g + seed + 31.7), e = h21(g + seed + 63.1);
            float2 o = g + 0.5 + 0.36 * float2(a * 2 - 1, b * 2 - 1);
            // Tettest rundt gatenivå, og aldri ned over fortauskanten
            float r = lerp(0.16, 0.50, frac(a * 7.3));
            float at = o.y / scale;
            float on = step(0.12 + 1.9 * abs(at - 0.53), e) * step(at + r / scale, 0.665);
            float d = length(q - o);
            float disc = smoothstep(r, r - blur, d) * (0.62 + 0.38 * smoothstep(r - 0.22, r, d));
            float3 col = lerp(C(255, 168, 84), C(222, 58, 78), step(0.42, b));
            col = lerp(col, C(64, 150, 170), step(0.74, b));
            col = lerp(col, C(255, 214, 160), step(0.90, b));
            float tw = 0.72 + 0.28 * sin(t * (0.25 + a) + b * 40);
            c += col * disc * on * tw * lerp(0.14, 0.50, e);
        }
    }
    return c;
}

float4 rain(float4 px : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float2 p = place(uv);
    // Vått glass forskyver lysene litt.
    float2 w = p + 0.006 * float2(n2(p * 9 + float2(0, -t * 0.25)) - 0.5, n2(p * 9 + 40 + float2(0, -t * 0.3)) - 0.5);
    float3 c = lerp(C(18, 10, 24), C(46, 16, 34), smoothstep(0, 0.62, p.y));
    c = lerp(c, C(16, 10, 20), smoothstep(0.62, 1, p.y));
    float2 drift = float2(t * 0.006, 0);
    // Under fortauskanten er det speilbildet i våt asfalt.
    float street = smoothstep(0.655, 0.665, w.y);
    float my = lerp(w.y, 0.66 - (w.y - 0.66) * 0.62 + 0.022 * (n2(float2(w.x * 26, w.y * 60 + t * 0.7)) - 0.5), street);
    float3 l = lights(float2(w.x + drift.x, my), 6.5, 3, 0.05) + lights(float2(w.x + drift.x * 1.6 + 9.3, my), 11, 57, 0.08) * 0.85 + lights(float2(w.x + drift.x * 2.2 + 4.1, my), 19, 113, 0.14);
    // Hus i mørket bak lysene
    float hc = floor(p.x * 7 + 40), hb = floor(p.x * 4.1 + 70);
    c = lerp(c, C(30, 13, 30), step(0.50 - 0.30 * h11(hb), p.y) * step(p.y, 0.66));
    c = lerp(c, C(22, 10, 24), step(0.56 - 0.24 * h11(hc + 9), p.y) * step(p.y, 0.66));
    c += C(255, 130, 70) * 0.16 * exp(-abs(p.y - 0.655) * 13);
    c += l * lerp(1, 0.50 * saturate(1.62 - w.y), street);
    // Regnstreker i tre dybder
    for (int i = 0; i < 3; i++) {
        float z = 1 + i * 0.7;
        float2 q = float2(p.x * 46 * z + p.y * 3.2, p.y * 1.5 * z - t * (2.3 - i * 0.35));
        float col = floor(q.x);
        q.y += h11(col + i * 91) * 7;
        float e = h21(float2(col, floor(q.y)) + i * 17);
        float2 f = float2(frac(q.x) - 0.5, frac(q.y));
        float len = 0.10 + 0.22 * frac(e * 13);
        float s = smoothstep(0.16, 0.02, abs(f.x)) * smoothstep(0, len, f.y) * smoothstep(len + 0.02, len, f.y);
        c += (C(190, 200, 225) * 0.11 + l * 0.22) * s * step(0.45, e) / z;
    }
    return done(c, px);
}

// ---- Morgen i skogen ----

// Høyden på granene i ett lag, der `p` er 0 ved bakken og vokser oppover.
float spruce(float2 p, float seed, float gap, float wide) {
    float d = -1;
    float id = floor(p.x);
    float side = step(0.5, p.x - id) * 2 - 1;
    for (int i = 0; i <= 1; i++) {
        float g = id + side * i;
        float a = h11(g + seed), b = h11(g * 1.7 + seed + 9);
        float x = p.x - g - 0.5 - 0.34 * (a * 2 - 1);
        float top = lerp(0.62, 1.55, b);
        // Ingen trær der noe annet skal stå
        top *= step(wide, abs(g + 0.5 - gap));
        float y = top - p.y;
        // Greinene er sagtenner som blir bredere nedover.
        float n = y * lerp(9, 7, a);
        float half_w = (0.055 + 0.30 * y / max(top, 0.1)) * (0.52 + 0.48 * frac(n)) * smoothstep(0, 0.05, y);
        d = max(d, min(half_w - abs(x), y));
        d = max(d, min(min(0.020 + 0.012 * y, y * 0.12) - abs(x), y));
    }
    return d;
}

float4 forest(float4 px : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float2 p = place(uv);
    float2 s = float2(-0.30 * narrow() * narrow(), 0.36);
    float r = length(p - s);
    float3 c = lerp(C(244, 196, 148), C(255, 226, 184), smoothstep(0, 0.5, p.y));
    c = lerp(c, C(255, 236, 196), 0.85 * exp(-r * 3.6));
    c = lerp(c, C(255, 252, 240), edge(0.070 - r));
    // Fugler langt borte
    for (int j = 0; j < 5; j++) {
        float2 b = p - float2(frac(t * 0.011 + j * 0.031 + 0.2) * 2.6 - 1.3, 0.17 + 0.018 * j * (j & 1 ? 1 : -1) + 0.012 * sin(t * 0.4 + j));
        float flap = 0.35 + 0.65 * abs(sin(t * 4.2 + j * 1.3));
        float wing = abs(b.y + abs(b.x) * flap * 0.8 - 0.002);
        c = lerp(c, C(92, 60, 62), edge(0.0011 - wing) * step(abs(b.x), 0.0085));
    }
    float2 v = p - s;
    float ang = v.x / (abs(v.x) + abs(v.y) + 0.0001);
    float ray = n1(ang * 13 + 40 + t * 0.05) * n1(ang * 31 + 90 - t * 0.07);
    ray = smoothstep(0.16, 0.72, ray) * 0.62 * exp(-r * 1.15) * smoothstep(0.06, 0.30, r);
    for (int i = 0; i < 6; i++) {
        float k = i / 5.0;
        float scale = lerp(17, 3.1, sqrt(k));
        float ground = lerp(0.56, 1.10, k * (0.55 + 0.45 * k)) + 0.018 * sin(p.x * 3.1 + i * 2.2);
        float sway = 0.006 * sin(t * 0.55 + i + p.x * 2) * k;
        float2 q = float2((p.x + sway * (ground - p.y)) * scale + i * 13.7, (ground - p.y) * scale * 0.62);
        float d = max(spruce(q, i * 37.3, 0, -1) / scale, p.y - ground);
        float3 col = lerp(C(226, 168, 136), C(150, 96, 92), saturate(k * 2.2));
        col = lerp(col, C(28, 34, 42), saturate(k * 1.9 - 0.8));
        c = lerp(c, col, edge(d));
        // Tåken ligger mellom lagene og driver sakte.
        float m = haze(float2(p.x * (1.3 + k) - t * (0.018 + 0.022 * k) + i * 5, p.y * 3.2 + i));
        float low = smoothstep(ground - 0.36, ground + 0.02, p.y);
        c = lerp(c, C(255, 220, 182), low * smoothstep(0.24, 0.78, m) * lerp(0.80, 0.16, k));
        // Solstråler gjennom tåken, bak de nærmeste trærne
        if (i == 3) c = lerp(c, C(255, 234, 194), ray);
    }
    return done(c, px);
}

// ---- Hytta ----

float ridge(float x, float seed) { return n1(x + seed) * 0.62 + n1(x * 2.3 + seed * 2) * 0.27 + n1(x * 5.1 + seed * 3) * 0.11; }

float4 cabin(float4 px : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float2 p = place(uv) + float2(0.30 * (1 - narrow()), 0);
    float3 c = lerp(C(14, 26, 50), C(56, 78, 118), smoothstep(0, 0.62, p.y));
    c = lerp(c, C(150, 104, 122), smoothstep(0.36, 0.66, p.y) * 0.55);
    float2 g = floor(p * 58);
    float st = h21(g);
    float2 o = (g + 0.5 + 0.35 * (float2(h21(g + 7), h21(g + 13)) * 2 - 1)) / 58;
    c += smoothstep(0.0017, 0.0004, length(p - o)) * step(0.93, st) * (0.5 + 0.5 * sin(t * (0.5 + st * 2) + st * 90)) * smoothstep(0.42, 0.08, p.y);
    c = lerp(c, C(66, 82, 122), edge(p.y - (0.56 - 0.20 * ridge(p.x * 1.7, 4))));
    c = lerp(c, C(44, 60, 98), edge(p.y - (0.64 - 0.17 * ridge(p.x * 2.4, 19))));

    // Graner bak hytta
    float2 q = float2(p.x * 7.5 + 3.3, (0.725 - p.y) * 7.5 * 0.62);
    float tr = spruce(q, 71, 0.20 * 7.5 + 3.3, 1.35) / 7.5;
    c = lerp(c, C(20, 32, 58), edge(tr));

    float snow = 0.70 + 0.018 * sin(p.x * 2.6 + 0.6) + 0.008 * sin(p.x * 7.1);
    float2 b = p - float2(0.20, 0.70);
    // Røyk fra pipa
    float up = -0.155 - b.y;
    float2 sp = float2(b.x - 0.062 - 0.07 * up - 0.020 * sin(up * 16 - t * 0.7) * saturate(up * 5), up);
    float puff = fbm(float2(sp.x * 16, up * 9 - t * 0.42)) * smoothstep(0.012 + up * 0.22, 0, abs(sp.x)) * step(0, up) * smoothstep(0.42, 0.02, up);
    c = lerp(c, C(176, 178, 200), saturate(puff * 1.15));
    float flick = 0.94 + 0.06 * n1(t * 2.3) - 0.03 * n1(t * 9.1);
    // Vegg, dør, pipe og tak
    c = lerp(c, C(58, 38, 44), edge(-box(b - float2(0.062, -0.130), float2(0.013, 0.040), 0.001)));
    c = lerp(c, C(170, 182, 210), edge(-box(b - float2(0.062, -0.172), float2(0.016, 0.005), 0.003)));
    float wall = -box(b - float2(0, -0.030), float2(0.108, 0.062), 0.001);
    float3 wood = C(66, 34, 40) * (0.84 + 0.16 * step(0.16, frac(b.y * 74)));
    c = lerp(c, wood, edge(wall));
    float roof = min(b.y + 0.166 - abs(b.x) * 0.60, -0.076 + 0.012 - b.y + 0.010);
    roof = min(roof, 0.142 - abs(b.x));
    c = lerp(c, C(196, 208, 232), edge(roof));
    c = lerp(c, C(226, 234, 250), edge(min(roof, 0.017 - (b.y + 0.166 - abs(b.x) * 0.60))));
    float win = -box(b - float2(0.036, -0.026), float2(0.031, 0.026), 0.002);
    float bars = min(abs(b.x - 0.036) - 0.0017, abs(b.y + 0.026) - 0.0017);
    c = lerp(c, C(255, 200, 110) * flick, edge(min(win, bars)));
    c = lerp(c, C(38, 20, 26), edge(-box(b - float2(-0.052, -0.012), float2(0.021, 0.046), 0.002)));

    // Snøen foran, med lyset fra vinduet
    float3 ground = lerp(C(150, 166, 206), C(84, 104, 154), smoothstep(snow, 1.02, p.y));
    ground = lerp(ground, C(255, 190, 112), saturate(flick * 0.95 * exp(-length((p - float2(0.236, 0.722)) * float2(5.2, 15)))));
    ground *= 1 - 0.13 * smoothstep(0.42, 0.62, n2(p * float2(5, 17)));
    c = lerp(c, ground, edge(p.y - snow));
    c += C(255, 176, 96) * flick * 0.34 * exp(-length(b - float2(0.036, -0.026)) * 11);
    // Store graner i forgrunnen
    float2 f = float2(p.x * 2.9 + 0.37, (1.05 - p.y) * 2.9 * 0.60);
    c = lerp(c, C(9, 17, 34), edge(spruce(f, 23, 0.95, 1.6) / 2.9));

    // Snøfall i fem dybder
    for (int i = 0; i < 5; i++) {
        float z = 7 + i * 5.5;
        float2 u = float2(p.x + 0.035 * sin(t * 0.33 + i * 2 + p.y * 3), p.y - t * (0.105 - 0.012 * i));
        u = u * z + i * 23.7;
        float2 id = floor(u);
        float a = h21(id), e = h21(id + 51.3);
        float2 m = frac(u) - 0.5 - 0.32 * (float2(a, e) * 2 - 1);
        float rr = lerp(0.030, 0.085, frac(a * 9.1));
        c += smoothstep(rr, rr * 0.25, length(m)) * step(0.28, e) * lerp(0.75, 0.34, i / 4.0) * C(226, 234, 252);
    }
    return done(c, px);
}

// ---- Glør ----

float4 embers(float4 px : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float2 p = place(uv);
    float y = 1 - p.y;
    float2 q = float2(p.x * 2.3, y * 2.0 - t * 0.17);
    float2 w = float2(n2(q * 1.5 + 5 + t * 0.05), n2(q * 1.5 + 60 - t * 0.04));
    float f = fbm(q + w * 1.25);
    float h = f * 1.30 + 0.24 - y * 1.55;
    float bed = fbm(float2(p.x * 6, y * 10) + 30) + 0.10 * sin(t * 0.7 + p.x * 5);
    // Kullene nederst: mørke skorper med lys i sprekkene
    float crack = 1 - abs(bed * 2 - 1.02) * 3.4;
    h = lerp(h, 0.30 + 0.62 * saturate(crack) + 0.16 * sin(t * 0.5 + bed * 9), smoothstep(0.20, 0.03, y) * 0.86);
    h = saturate(h);
    float3 c = lerp(C(15, 7, 11), C(38, 10, 17), smoothstep(0.95, 0.2, y));
    c = lerp(c, C(116, 22, 30), smoothstep(0.05, 0.42, h));
    c = lerp(c, C(214, 66, 48), smoothstep(0.34, 0.66, h));
    c = lerp(c, C(255, 150, 66), smoothstep(0.58, 0.86, h));
    c = lerp(c, C(255, 220, 150), smoothstep(0.82, 1.05, h));
    // Gnister
    for (int i = 0; i < 4; i++) {
        float z = 6.5 + i * 4;
        float2 u = float2(p.x + 0.045 * sin(t * 0.6 + y * 6 + i * 2.1) * (0.3 + y), y - t * (0.125 - 0.016 * i));
        u = u * z + i * 31.3;
        float2 id = floor(u);
        float a = h21(id), e = h21(id + 77.7);
        float2 m = frac(u) - 0.5 - 0.34 * (float2(a, e) * 2 - 1);
        m.y *= 0.55;
        float life = saturate(1.12 - y * (0.75 + a * 0.9)) * (0.55 + 0.45 * sin(t * (3 + a * 5) + e * 50));
        float d = length(m);
        c += (C(255, 190, 110) * smoothstep(0.045, 0.012, d) + C(255, 96, 40) * 0.30 * exp(-d * 17)) * step(0.48, e) * life;
    }
    return done(c, px);
}

// ---- Nordlys ----

float4 aurora(float4 px : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float2 p = place(uv);
    const float shore = 0.735;
    float water = step(shore, p.y);
    float dy = p.y - shore;
    // Under strandlinjen ser vi himmelen speilet i vannet.
    float2 s = p;
    s.y = lerp(p.y, shore - dy * 1.65, water);
    s.x += water * (n2(float2(p.x * 13, p.y * 120 - t * 0.5)) - 0.5) * (0.010 + dy * 0.10);

    float3 c = lerp(C(7, 14, 30), C(20, 52, 72), smoothstep(0, 0.74, s.y));
    float2 g = floor(s * 64);
    float st = h21(g);
    float2 o = (g + 0.5 + 0.35 * (float2(h21(g + 7), h21(g + 13)) * 2 - 1)) / 64;
    c += smoothstep(0.0016, 0.0004, length(s - o)) * step(0.90, st) * (0.55 + 0.45 * sin(t * (0.4 + st * 2) + st * 90)) * (1 - 0.7 * water);
    for (int i = 0; i < 3; i++) {
        float x = s.x + i * 0.37;
        float fold = n1(x * 1.15 + t * 0.022 + i * 11) + 0.42 * n1(x * 2.9 - t * 0.040 + i * 23) + 0.10 * n1(x * 9 + t * 0.10 + i * 5);
        float base = 0.60 - i * 0.075 - 0.245 * fold + 0.08;
        float up = base - s.y;
        float fine = n1(x * 46 + fold * 16 + t * 0.35 + i * 9) * 0.55 + n1(x * 17 - t * 0.17 + i * 3) * 0.45;
        float tall = lerp(0.10, 0.27, n1(x * 2.1 + t * 0.06 + i * 31));
        float glow = up > 0 ? exp(-up / tall) * (0.42 + 0.95 * fine) : exp(up * 62);
        float where = smoothstep(0.14, 0.62, n1(x * 0.9 - t * 0.026 + i * 47));
        float3 low = lerp(C(58, 236, 164), C(86, 214, 204), i * 0.5);
        float3 col = lerp(low, C(196, 74, 128), saturate(up * 4.2 - 0.12));
        c += col * glow * where * lerp(0.80, 0.42, i * 0.5);
    }
    // Fjell på den andre siden, og speilbildet av dem
    float m1 = 0.675 - 0.225 * pow(ridge(p.x * 1.55, 7), 1.35);
    float m2 = 0.715 - 0.130 * ridge(p.x * 2.9, 33);
    float3 far = lerp(C(24, 44, 62), C(15, 30, 44), smoothstep(m1, shore, s.y));
    c = lerp(c, far, edge(s.y - m1));
    c = lerp(c, C(9, 19, 28), edge(s.y - m2));
    c *= lerp(1, 0.66 - dy * 0.9, water);
    c += C(110, 170, 180) * 0.10 * exp(-abs(dy) * 210);
    return done(c, px);
}

// ---- Været, som legges oppå hvilken som helst bakgrunn ----
// Fargen er ganget med dekningen på forhånd, så lys kan legges til uten å dekke noe.

float4 sky(float4 px : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float2 p = place(uv);
    float3 c = 0;
    // Skydekket demper bakgrunnen litt.
    float a = 0.15 * air.x + 0.05 * air.y;
    if (air.z > 0) {
        float f = fbm(float2(p.x * 1.1 - t * 0.012 - drift.x * 0.035, p.y * 2.1 + t * 0.004)) * 0.62 + fbm(float2(p.x * 2.4 - t * 0.022 - drift.x * 0.062 + 7, p.y * 3.9 + 3)) * 0.38;
        float d = air.z * (0.20 + 0.72 * smoothstep(0.05, 0.95, p.y)) * smoothstep(0.26, 0.70, f);
        c = C(200, 206, 214) * d;
        a = d + a * (1 - d);
    }
    if (air.x > 0) {
        for (int i = 0; i < 4; i++) {
            float z = 1 + i * 0.62;
            float2 q = float2((p.x - p.y * (0.02 + air.w * 0.36)) * 40 * z, p.y * 1.25 * z - t * (2.75 - i * 0.40));
            float col = floor(q.x);
            q.y += h11(col + i * 91) * 7;
            float e = h21(float2(col, floor(q.y)) + i * 17);
            float2 g = float2(frac(q.x) - 0.5, frac(q.y));
            float len = 0.10 + 0.24 * frac(e * 13);
            float s = smoothstep(0.13, 0.02, abs(g.x)) * smoothstep(0, len, g.y) * smoothstep(len + 0.02, len, g.y);
            float few = 1 - lerp(0.12, 0.72, air.x);
            s *= smoothstep(few - 0.02, few + 0.02, e) * lerp(0.44, 0.17, i / 3.0) * saturate(air.x * 8);
            c = C(206, 216, 234) * s + c * (1 - s);
            a = s + a * (1 - s);
        }
    }
    if (air.y > 0) {
        for (int j = 0; j < 7; j++) {
            float k = j / 6.0;
            float z = lerp(3.6, 34, k * (0.45 + 0.55 * k));
            float fall = lerp(0.155, 0.055, k);
            float2 u = float2(p.x - drift.x * lerp(0.24, 0.07, k) + lerp(0.050, 0.014, k) * sin(t * lerp(0.42, 0.75, k) + j * 2.1 + p.y * 3.4), p.y - t * fall);
            u = u * z + j * 23.7;
            float2 id = floor(u);
            float h = h21(id), e = h21(id + 51.3), few = 1 - lerp(0.10, 0.78, air.y);
            float2 m = frac(u) - 0.5 - 0.33 * (float2(h, e) * 2 - 1);
            // De nærmeste er store og uskarpe.
            float r = lerp(0.050, 0.110, frac(h * 9.1)) * lerp(0.80, 1.05, k);
            float s = smoothstep(r, r * lerp(0.10, 0.45, k), length(m)) * smoothstep(few - 0.02, few + 0.02, e) * saturate(air.y * 8) * lerp(0.62, 0.80, sin(k * 3.1416)) * lerp(1, 0.62, k);
            c = C(244, 247, 255) * s + c * (1 - s);
            a = s + a * (1 - s);
        }
    }
    c += C(196, 208, 255) * flash * 0.34 * (1 - 0.55 * p.y);
    return float4(c, a);
}
