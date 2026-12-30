// Bevegelse mellom to bilder, funnet fra grovt til fint. Flyten er symmetrisk:
// punktet x midt mellom bildene lå i x - f/2 i det første og x + f/2 i det andre.
cbuffer C : register(b0) { float4 px; float4 opt; };
Texture2D t0 : register(t0);
Texture2D t1 : register(t1);
Texture2D t2 : register(t2);
SamplerState s0 : register(s0);

void vs(uint id : SV_VertexID, out float4 p : SV_Position, out float2 uv : TEXCOORD0) {
    float2 q = float2((id << 1) & 2, id & 2);
    p = float4(q.x * 2 - 1, 1 - q.y * 2, 0, 1);
    uv = q;
}

// Lysstyrke i lav oppløsning. px.xy er størrelsen på en piksel i målet.
#define GRID4(EXPR) \
    float s = 0; \
    [unroll] for (int y = 0; y < 4; y++) [unroll] for (int x = 0; x < 4; x++) { \
        float2 o = uv + (float2(x, y) - 1.5) * 0.25 * px.xy; s += EXPR; } \
    return s / 16;
float4 luma_y(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target { GRID4(t0.SampleLevel(s0, o, 0).r) }
float4 luma_rgb(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    GRID4(dot(t0.SampleLevel(s0, o, 0).rgb, float3(0.299, 0.587, 0.114)))
}

// Halverer (opt.x = 1) eller beholder størrelsen, og legger ved stigningen i x og y.
float lum(float2 uv) {
    if (opt.x < 0.5) return t0.SampleLevel(s0, uv, 0).r;
    float2 o = px.xy * 0.25;
    return 0.25 * (t0.SampleLevel(s0, uv - o, 0).r + t0.SampleLevel(s0, uv + o, 0).r
                 + t0.SampleLevel(s0, uv + float2(o.x, -o.y), 0).r + t0.SampleLevel(s0, uv + float2(-o.x, o.y), 0).r);
}
float4 level(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float2 dx = float2(px.x, 0), dy = float2(0, px.y);
    return float4(lum(uv), 0.5 * (lum(uv + dx) - lum(uv - dx)), 0.5 * (lum(uv + dy) - lum(uv - dy)), 1);
}

// Hvor dårlig to utsnitt passer sammen
float cost(float2 uv, float2 f) {
    float s = 0;
    [unroll] for (int y = 0; y < 3; y++) [unroll] for (int x = 0; x < 3; x++) {
        float2 o = uv + (float2(x, y) - 1) * 1.5 * px.xy;
        s += abs(t0.SampleLevel(s0, o - f * 0.5, 0).x - t1.SampleLevel(s0, o + f * 0.5, 0).x);
    }
    return s / 9;
}

// t0, t1: nivåene med stigning. t2: flyten fra nivået over. px.zw: pikselstørrelse der.
float4 flow(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float2 best = 0;
    if (opt.x > 0.5) {
        best = t2.SampleLevel(s0, uv, 0).xy;
        float c = cost(uv, best) - 0.002;
        // Naboene kjenner kanskje bevegelsen bedre, særlig langs kanter
        [unroll] for (int i = 0; i < 5; i++) {
            float2 d = i == 0 ? float2(-1, -1) : i == 1 ? float2(1, -1) : i == 2 ? float2(-1, 1) : float2(1, 1);
            float2 f = i == 4 ? float2(0, 0) : t2.SampleLevel(s0, uv + d * px.zw, 0).xy;
            float n = cost(uv, f);
            if (n < c) { c = n; best = f; }
        }
    }
    float res = 0;
    [unroll] for (int k = 0; k < 3; k++) {
        float3 g = 0; float2 b = 0; res = 0;
        [unroll] for (int y = 0; y < 5; y++) [unroll] for (int x = 0; x < 5; x++) {
            float2 q = float2(x, y) - 2;
            float2 o = uv + q * px.xy;
            float3 a = t0.SampleLevel(s0, o - best * 0.5, 0).xyz, c = t1.SampleLevel(s0, o + best * 0.5, 0).xyz;
            float w = exp(-dot(q, q) * 0.22);
            float2 d = 0.5 * (a.yz + c.yz);
            float r = c.x - a.x;
            g += w * float3(d.x * d.x, d.x * d.y, d.y * d.y);
            b += w * d * r;
            res += w * abs(r);
        }
        g.xz += 0.0006;
        float det = g.x * g.z - g.y * g.y;
        float2 move = -float2(g.z * b.x - g.y * b.y, g.x * b.y - g.y * b.x) / det;
        best += clamp(move, -1.5, 1.5) * px.xy;
    }
    return float4(best, res / 9.2, 1);
}

// Glatter flyten; sikre naboer teller mest.
float4 relax(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float4 s = 0; float n = 0;
    float2 m = t2.SampleLevel(s0, uv, 0).xy;
    [unroll] for (int y = 0; y < 3; y++) [unroll] for (int x = 0; x < 3; x++) {
        float2 q = float2(x, y) - 1;
        float4 f = t2.SampleLevel(s0, uv + q * px.xy, 0);
        float2 d = (f.xy - m) / px.xy;
        float w = exp(-dot(q, q) * 0.5) / (0.004 + f.z) / (1 + dot(d, d) * 0.5);
        s += f * w; n += w;
    }
    return s / n;
}

// Gjennomsnittlig feil over hele bildet, til å kjenne igjen klipp.
float4 total(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float s = 0;
    [unroll] for (int y = 0; y < 8; y++) [unroll] for (int x = 0; x < 8; x++) s += t2.SampleLevel(s0, (float2(x, y) + 0.5) / 8, 0).z;
    return s / 64;
}
