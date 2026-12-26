//! Verre liquide calé sur le HyperGlass de rustyfiles (MIT, github.com/gelenmedya/rustyfiles ; modèle optique
//! d'après tomacco/amazing-glass, MIT, (c) 2026 Ivan Tomac) : mêmes formules et mêmes nombres, code réécrit ici.
//! Voir NOTICE.txt.
use windows::core::{Result, PCSTR};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const HLSL: &str = r#"
cbuffer CB : register(b0) {
    float4 uWin;   // taille px, échelle, mode (0 verre, 1 réduction, 2 image brute)
    float4 uBox;   // centre px, demi-taille
    float4 uShape; // rayon, épaisseur, part du bord, bord maxi
    float4 uLook;  // flou, saturation, luminosité, contraste
    float4 uTint;
    float4 uRim;   // reflet, largeur, trait sombre, part de flou au bord
    float4 uShadow;// opacité, décalage, portée, opacité générale
};
Texture2D tA : register(t0);
SamplerState sLin : register(s0);

float4 VS(uint id : SV_VertexID) : SV_Position {
    float2 p = float2((id << 1) & 2, id & 2);
    return float4(p * float2(2, -2) + float2(-1, 1), 0, 1);
}
// Réduction à 13 points : un niveau de flou.
float4 PSDown(float4 pos : SV_Position) : SV_Target {
    float2 uv = pos.xy / uWin.xy, t = uBox.xy;
    float2 o[13] = { float2(0,0), float2(-2,2), float2(2,2), float2(-2,-2), float2(2,-2), float2(0,2), float2(-2,0),
                     float2(2,0), float2(0,-2), float2(-1,1), float2(1,1), float2(-1,-1), float2(1,-1) };
    float w[13] = { 0.125, 0.03125, 0.03125, 0.03125, 0.03125, 0.0625, 0.0625, 0.0625, 0.0625, 0.125, 0.125, 0.125, 0.125 };
    float4 c = 0;
    for (int i = 0; i < 13; i++) c += tA.SampleLevel(sLin, uv + t * o[i], 0) * w[i];
    return c;
}
float Dist(float2 p, float2 h, float r, out float2 n) {
    float2 q = abs(p) - (h - r);
    float2 sg = float2(p.x >= 0 ? 1 : -1, p.y >= 0 ? 1 : -1);
    if (q.x > 0 && q.y > 0) { float l = length(q); n = q / l * sg; return l - r; }
    n = q.x > q.y ? float2(sg.x, 0) : float2(0, sg.y);
    return max(q.x, q.y) - r;
}
float Height(float t) { return pow(max(t * (4 - t * (6 - t * (4 - t))), 0), 0.25); }
// Loi de Snell : de combien le bord bombé dévie l'image (verre d'indice 1,5).
float Shift(float t, float B, float T) {
    if (t >= 1) return 0;
    float a = max(t, 0.001);
    float inc = atan((Height(min(a + 0.001, 1)) - Height(a)) / 0.001 * T / B);
    return T * tan(inc - asin(sin(inc) / 1.5));
}
float4 PSGlass(float4 pos : SV_Position) : SV_Target {
    if (uWin.w > 1.5) return float4(tA.SampleLevel(sLin, pos.xy / uWin.xy, 0).rgb, 1);
    float s = uWin.z;
    float2 p = (pos.xy - uBox.xy) / s, h = uBox.zw;
    float r = min(uShape.x, min(h.x, h.y));
    float shortSide = 2 * min(h.x, h.y);
    float B = max(4, min(uShape.w, shortSide * uShape.z));
    float2 n, nt;
    Dist(p, h, min(max(r, B), min(h.x, h.y)), n);
    float D = -Dist(p, h, r, nt);
    float cov = saturate(D * s + 0.5);
    float2 ns;
    float ds = Dist(p - float2(0, uShadow.y), h, r, ns);
    float st = saturate(ds / uShadow.z);
    float sh = uShadow.x * (1 - st * st * (3 - 2 * st)) * (1 - cov);
    float3 col = 0;
    if (cov > 0) {
        float t = saturate(D / B);
        float2 v = -n * Shift(t, B, B * uShape.y);
        float lod = log2(max(1, 1.2 * uLook.x * s)) * lerp(uRim.w, 1, smoothstep(0, 1, t));
        float3 c = tA.SampleLevel(sLin, (pos.xy + v * s) / uWin.xy, lod).rgb;
        float luma = dot(c, float3(0.2126, 0.7152, 0.0722));
        c = saturate(lerp(luma.xxx, c, uLook.y));
        c = saturate(c * (uLook.z * uLook.w) + 0.5 * (1 - uLook.w));
        c = lerp(c, uTint.rgb, uTint.a);
        // Reflet venu d'en haut à gauche et fin trait sombre à l'opposé.
        float2 L = float2(-0.7071, -0.7071);
        float facing = dot(n, L);
        float lit = pow(max(0, facing), 1.6), back = pow(max(0, -facing), 2.2) * 0.55;
        float Dd = D * s, rw = max(uRim.y * s, 1), aa = saturate(Dd + 1);
        float line1 = exp(-(Dd / rw) * (Dd / rw)) * (0.22 + 0.78 * (lit + back));
        float soft = exp(-Dd / (0.55 * B * s)) * 0.22 * (lit + 0.6 * back);
        float dz = (Dd - 1.6 * rw) / (0.9 * rw);
        c = lerp(c, 1, min(1, (line1 + soft) * aa * uRim.x));
        col = lerp(c, 0, exp(-dz * dz) * uRim.z * aa * (1 - lit));
    }
    return float4(col * cov, cov + sh) * uShadow.w;
}
"#;

/// Les nombres du verre, tirés des réglages HyperGlass de rustyfiles (0 à 100).
#[derive(Clone, Copy, PartialEq)]
pub struct Look {
    depth: f32,
    blur: f32,
    saturate: f32,
    lum: f32,
    tint: f32,
    pub shadow: f32,
}

fn piece(v: f32, at: f32, lo: f32, def: f32, hi: f32) -> f32 {
    if v <= at { def + (def - lo) * (v / at - 1.0) } else { def + (hi - def) * ((v - at) / (100.0 - at)) }
}

impl Look {
    pub fn from_settings(toml: &str) -> Look {
        let get = |key: &str, def: f32| {
            toml.lines()
                .find_map(|l| l.strip_prefix(key)?.trim_start().strip_prefix('=')?.trim().parse::<f32>().ok())
                .unwrap_or(def)
                .clamp(0.0, 100.0)
        };
        let (frost, tint, refraction, saturation) =
            (get("hg_frost", 52.0), get("hg_tint", 50.0), get("hg_refraction", 67.0), get("hg_saturation", 62.0));
        Look {
            depth: piece(refraction, 67.0, 0.0, 1.6, 2.4),
            blur: piece(frost, 52.0, 0.0, 10.351, 20.0),
            saturate: piece(saturation, 62.0, 1.0, 2.252, 3.0),
            lum: piece(tint, 50.0, 1.0, 0.80, 0.60),
            tint: piece(tint, 50.0, 0.0, 0.10, 0.20),
            shadow: 0.0,
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct Cb {
    win: [f32; 4],
    boxx: [f32; 4],
    shape: [f32; 4],
    look: [f32; 4],
    tint: [f32; 4],
    rim: [f32; 4],
    shadow: [f32; 4],
}

/// Une plaque : rectangle en points (96 ppp), rayon et opacité.
pub struct Plate {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub radius: f32,
    pub alpha: f32,
}

pub struct Glass {
    ctx: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    down: ID3D11PixelShader,
    glass: ID3D11PixelShader,
    cb: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    blend: ID3D11BlendState,
    pyramid: ID3D11Texture2D,
    all: ID3D11ShaderResourceView,
    levels: Vec<(ID3D11ShaderResourceView, ID3D11RenderTargetView, u32, u32)>,
    size: (u32, u32),
}

unsafe fn compile(entry: &[u8], target: &[u8]) -> Result<Vec<u8>> {
    let mut code = None;
    D3DCompile(
        HLSL.as_ptr() as *const _, HLSL.len(), PCSTR::null(), None, None,
        PCSTR(entry.as_ptr()), PCSTR(target.as_ptr()), 0, 0, &mut code, None,
    )?;
    let blob = code.unwrap();
    Ok(std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()).to_vec())
}

impl Glass {
    pub unsafe fn new(d3d: &ID3D11Device, ctx: &ID3D11DeviceContext, w: u32, h: u32) -> Result<Glass> {
        let (mut vs, mut down, mut glass) = (None, None, None);
        d3d.CreateVertexShader(&compile(b"VS\0", b"vs_5_0\0")?, None, Some(&mut vs))?;
        d3d.CreatePixelShader(&compile(b"PSDown\0", b"ps_5_0\0")?, None, Some(&mut down))?;
        d3d.CreatePixelShader(&compile(b"PSGlass\0", b"ps_5_0\0")?, None, Some(&mut glass))?;
        let bd = D3D11_BUFFER_DESC {
            ByteWidth: std::mem::size_of::<Cb>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let mut cb = None;
        d3d.CreateBuffer(&bd, None, Some(&mut cb))?;
        let sd = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let mut sampler = None;
        d3d.CreateSamplerState(&sd, Some(&mut sampler))?;
        let mut bl = D3D11_BLEND_DESC::default();
        bl.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let mut blend = None;
        d3d.CreateBlendState(&bl, Some(&mut blend))?;

        let count = 7u32.min(32 - w.min(h).leading_zeros());
        let td = D3D11_TEXTURE2D_DESC {
            Width: w, Height: h, MipLevels: count, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32, ..Default::default()
        };
        let mut pyramid = None;
        d3d.CreateTexture2D(&td, None, Some(&mut pyramid))?;
        let pyramid: ID3D11Texture2D = pyramid.unwrap();
        let mut all = None;
        d3d.CreateShaderResourceView(&pyramid, None, Some(&mut all))?;
        let mut levels = Vec::new();
        for i in 0..count {
            let sv = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: i, MipLevels: 1 } },
            };
            let rv = D3D11_RENDER_TARGET_VIEW_DESC {
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: i } },
            };
            let (mut s, mut r) = (None, None);
            d3d.CreateShaderResourceView(&pyramid, Some(&sv), Some(&mut s))?;
            d3d.CreateRenderTargetView(&pyramid, Some(&rv), Some(&mut r))?;
            levels.push((s.unwrap(), r.unwrap(), (w >> i).max(1), (h >> i).max(1)));
        }
        Ok(Glass {
            ctx: ctx.clone(), vs: vs.unwrap(), down: down.unwrap(), glass: glass.unwrap(), cb: cb.unwrap(),
            sampler: sampler.unwrap(), blend: blend.unwrap(), pyramid, all: all.unwrap(), levels, size: (w, h),
        })
    }

    unsafe fn pass(&self, rtv: &ID3D11RenderTargetView, w: u32, h: u32, ps: &ID3D11PixelShader, srv: &ID3D11ShaderResourceView, cb: &Cb, blend: bool) {
        let c = &self.ctx;
        c.PSSetShaderResources(0, Some(&[None]));
        c.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
        c.UpdateSubresource(&self.cb, 0, None, cb as *const Cb as *const _, 0, 0);
        c.RSSetState(None);
        c.OMSetDepthStencilState(None, 0);
        c.OMSetBlendState(if blend { Some(&self.blend) } else { None }, None, 0xffff_ffff);
        c.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: w as f32, Height: h as f32, MaxDepth: 1.0, ..Default::default() }]));
        c.IASetInputLayout(None);
        c.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        c.VSSetShader(&self.vs, None);
        c.GSSetShader(None, None);
        c.PSSetShader(ps, None);
        c.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
        c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
        c.PSSetShaderResources(0, Some(&[Some(srv.clone())]));
        c.Draw(3, 0);
    }

    /// À appeler quand l'image derrière a changé : refait les niveaux de flou.
    pub unsafe fn update(&self, source: &ID3D11Texture2D) {
        self.ctx.CopySubresourceRegion(&self.pyramid, 0, 0, 0, 0, source, 0, None);
        for i in 1..self.levels.len() {
            let (ref src, _, sw, sh) = self.levels[i - 1];
            let (_, ref dst, w, h) = self.levels[i];
            let cb = Cb { win: [w as f32, h as f32, 1.0, 1.0], boxx: [1.0 / sw as f32, 1.0 / sh as f32, 0.0, 0.0], ..Default::default() };
            self.pass(dst, w, h, &self.down, src, &cb, false);
        }
        self.ctx.OMSetRenderTargets(None, None);
    }

    pub unsafe fn draw(&self, target: &ID3D11RenderTargetView, scale: f32, look: &Look, plates: &[Plate], raw: bool) {
        let (w, h) = self.size;
        self.ctx.ClearRenderTargetView(target, &[0.0; 4]);
        if raw {
            let cb = Cb { win: [w as f32, h as f32, scale, 2.0], ..Default::default() };
            self.pass(target, w, h, &self.glass, &self.all, &cb, true);
        }
        for p in plates {
            let cb = Cb {
                win: [w as f32, h as f32, scale, 0.0],
                boxx: [(p.x + p.w / 2.0) * scale, (p.y + p.h / 2.0) * scale, p.w / 2.0, p.h / 2.0],
                // Sur une petite pièce, le bord courbé prend au plus un tiers du petit côté.
                shape: [p.radius, look.depth, if p.h.min(p.w) < 160.0 { 1.0 / 3.0 } else { 0.421 }, 44.0],
                look: [look.blur, look.saturate, look.lum, 1.0],
                tint: [20.0 / 255.0, 20.0 / 255.0, 24.0 / 255.0, look.tint],
                rim: [0.25, 0.3, 0.03, 0.12],
                shadow: [look.shadow, 3.0, 16.0, p.alpha],
            };
            self.pass(target, w, h, &self.glass, &self.all, &cb, true);
        }
        self.ctx.PSSetShaderResources(0, Some(&[None]));
        self.ctx.OMSetRenderTargets(None, None);
    }
}
