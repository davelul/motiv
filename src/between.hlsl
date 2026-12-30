// Legges etter shader.hlsl, og kompileres først når noen slår på økt bildefrekvens.
Texture2D n0 : register(t2);
Texture2D n1 : register(t3);
Texture2D motion : register(t4);
Texture2D misfit : register(t5);
SamplerState s1 : register(s1);

// Mellombilde: begge bildene flyttes langs bevegelsen og møtes ved tiden uvo.z.
float3 meet(float3 a, float3 b, float3 a0, float3 b0, float miss) {
    float t = uvo.z;
    // Klipp i videoen: ikke lag en overgang som aldri fantes.
    if (misfit.SampleLevel(s1, float2(0.5, 0.5), 0).r > 0.03) return t < 0.5 ? a0 : b0;
    float trust = 1 - smoothstep(0.06, 0.16, miss);
    return lerp(lerp(a0, b0, t), lerp(a, b, t), trust);
}
float4 mid_yuv(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float3 f = motion.SampleLevel(s1, uv, 0).xyz;
    float2 a = uv - f.xy * uvo.z, b = uv + f.xy * (1 - uvo.z);
    return color(meet(float3(t0.SampleLevel(s0, a, 0).r, t1.SampleLevel(s0, a, 0).rg), float3(n0.SampleLevel(s0, b, 0).r, n1.SampleLevel(s0, b, 0).rg),
                      float3(t0.SampleLevel(s0, uv, 0).r, t1.SampleLevel(s0, uv, 0).rg), float3(n0.SampleLevel(s0, uv, 0).r, n1.SampleLevel(s0, uv, 0).rg), f.z));
}
float4 mid_rgb(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float3 f = motion.SampleLevel(s1, uv, 0).xyz;
    float2 a = uv - f.xy * uvo.z, b = uv + f.xy * (1 - uvo.z);
    return color(meet(t0.SampleLevel(s0, a, 0).rgb, n0.SampleLevel(s0, b, 0).rgb, t0.SampleLevel(s0, uv, 0).rgb, n0.SampleLevel(s0, uv, 0).rgb, f.z));
}
