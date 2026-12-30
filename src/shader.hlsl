cbuffer C : register(b0) { float4 uvm; float4 uvo; float4 r; float4 g; float4 b; };
Texture2D t0 : register(t0);
Texture2D t1 : register(t1);
SamplerState s0 : register(s0);
void vs(uint id : SV_VertexID, out float4 p : SV_Position, out float2 uv : TEXCOORD0) {
    float2 q = float2((id << 1) & 2, id & 2);
    p = float4(q.x * 2 - 1, 1 - q.y * 2, 0, 1);
    uv = float2(dot(uvm.xy, q), dot(uvm.zw, q)) + uvo.xy;
}
// uvo.w: hvor gjennomsiktig bildet er. 0 når det tegnes alene.
float4 color(float3 c) {
    float4 v = float4(c, 1);
    return float4(saturate(float3(dot(r, v), dot(g, v), dot(b, v))), 1) * (1 - uvo.w);
}
float4 yuv(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    return color(float3(t0.Sample(s0, uv).r, t1.Sample(s0, uv).rg));
}
float4 rgb(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target { return color(t0.Sample(s0, uv).rgb); }
// Et lag som allerede er ganget med dekningen sin
float4 layer(float4 p : SV_Position, float2 uv : TEXCOORD0) : SV_Target { return t0.Sample(s0, uv); }
