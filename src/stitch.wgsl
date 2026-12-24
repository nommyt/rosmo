// The packed input layouts match FFmpeg rgb24 and rgb48le. An RGB48 thread owns
// two adjacent output pixels, keeping 48-bit writes word-aligned.
@group(0) @binding(0) var<storage,read> src:array<u32>;
@group(0) @binding(1) var<storage,read_write> dst:array<u32>;
@group(0) @binding(2) var<storage,read> p:array<vec4f>;
@group(0) @binding(3) var<storage,read> lut:array<vec4f>;
@group(0) @binding(4) var<storage,read> field:array<vec4f>;
fn matrix(i:u32)->mat3x3f{return mat3x3f(p[i].xyz,p[i+1].xyz,p[i+2].xyz);}
fn load_rgb(j:u32)->vec3f{
    if p[0].w>0.0 {
        let i=(j*3u)/2u;
        let a=src[i];let b=src[i+1u];
        if (j&1u)==0u {return vec3f(vec3u(a&65535u,a>>16u,b&65535u))/65535.0;}
        return vec3f(vec3u(a>>16u,b&65535u,b>>16u))/65535.0;
    }
    let i=j*3u;
    let k=i>>2u;
    let shift=(i&3u)*8u;
    var v=src[k]>>shift;
    if shift>8u {v|=src[k+1u]<<(32u-shift);}
    return unpack4x8unorm(v).xyz;
}
fn y10(j:u32)->f32 {
    return f32((src[j>>1u]>>((j&1u)*16u+6u))&1023u);
}
fn uv10(j:u32)->vec2f {
    let a=src[j];
    return vec2f(vec2u((a>>6u)&1023u,a>>22u));
}
// Limited-range BT.709, 10-bit, left-sited 4:2:0. Sample luma and
// interleaved chroma independently before converting to RGB.
fn p010(pt:vec2f,j:u32,n:u32)->vec3f {
    // One packed image or two consecutive P010 lens images. Address
    // luma in 16-bit samples and interleaved UV in 32-bit words.
    let separate=p[23].x>1.;
    let pitch=select(2u*n,n,separate);
    let origin=select(j*n,j*(n*n*3u/2u),separate);
    let i=origin+u32(pt.x)+pitch*u32(pt.y);
    let k=i+pitch;
    let f=fract(pt);
    let y=(mix(mix(y10(i),y10(i+1u),f.x),mix(y10(k),y10(k+1u),f.x),f.y)-64.)/876.;
    let cp=clamp((pt-vec2f(0.,0.5))*0.5,vec2f(0.),vec2f(f32(n)*0.5-1.001));
    let a=(origin+pitch*n)/2u+u32(cp.x)+(pitch/2u)*u32(cp.y);
    let b=a+pitch/2u;
    let t=fract(cp);
    let uv=(mix(mix(uv10(a),uv10(a+1u),t.x),mix(uv10(b),uv10(b+1u),t.x),t.y)-512.)/896.;
    return vec3f(y+1.5748*uv.y,y-0.187324*uv.x-0.468124*uv.y,y+1.8556*uv.x);
}
fn sample_lens(j:u32,d:vec3f,angle:f32)->vec3f{
    let n=p[0].z;
    let i=11u+j*3u;
    let a=p[i];let k=p[i+1u];let x=angle*angle;
    let r=angle*(1.+x*(k.x+x*(k.y+x*(k.z+x*(k.w+x*p[i+2u].x)))));
    let uv=a.zw+a.xy*d.xy*r/max(length(d.xy),1e-8);
    return sample_at(j,uv);
}
fn sample_at(j:u32,uv:vec2f)->vec3f{
    let n=p[0].z;
    let pt=clamp(uv*n-0.5,vec2f(0.),vec2f(n-1.001));
    if p[23].x>0. {return p010(pt,j,u32(n));}
    let start=u32(pt.x)+u32(n)*(j+2u*u32(pt.y));
    let end=start+2u*u32(n);
    let f=fract(pt);
    return mix(mix(load_rgb(start),load_rgb(start+1u),f.x),mix(load_rgb(end),load_rgb(end+1u),f.x),f.y);
}
fn lut_plane(i:u32,n:u32,f:vec3f)->vec3f{
    return mix(mix(lut[i].xyz,lut[i+1u].xyz,f.x),mix(lut[i+n].xyz,lut[i+n+1u].xyz,f.x),f.y);
}
fn grade(rgb:vec3f)->vec3f{
    var color=rgb;
    let n=u32(p[21].w);
    if n>1u{
        let v=clamp((rgb-p[21].xyz)*p[22].xyz,vec3f(0.),vec3f(f32(n-1u)));
        let grid=min(vec3u(v),vec3u(n-2u));
        let f=v-vec3f(grid);
        let i=grid.x+n*(grid.y+n*grid.z);
        let result=mix(lut_plane(i,n,f),lut_plane(i+n*n,n,f),f.z);
        if p[23].y>0. {return result;}
        color=mix(color,result,p[1].w);
    }
    color=(color*p[17].xyz-0.45)*p[17].w+0.45;
    let l=saturate(dot(color,vec3f(0.2126,0.7152,0.0722)));
    let z=1.-l;
    // A uniform fast path for footage with basic grades and optional
    // LUTs. No hue rotation, vibrance, black/white lift or gamma.
    if p[20].w>0. {
        let lum=l+l*z*(z*p[18].y+l*p[18].z);
        return saturate((color-l)*p[18].x+lum);
    }
    let lum=l+l*z*(z*p[18].y+l*p[18].z)+p[19].x*z*z*z+p[19].y*l*l*l;
    let spread=saturate(max(color.r,max(color.g,color.b))-min(color.r,min(color.g,color.b)));
    let sat=p[18].x*(1.+p[19].w*(1.-spread));
    let axis=vec3f(0.57735026);
    let v=color-l;
    let chroma=v*p[20].y+cross(axis,v)*p[20].x+axis*dot(axis,v)*(1.-p[20].y);
    let result=saturate(chroma*sat+lum);
    if p[19].z==1. {return result;}
    return pow(result,vec3f(p[19].z));
}
fn pixel(x:u32,y:u32)->vec3f{
    let wh=p[0].xy;
    let pt=(vec2f(f32(x),f32(y))+0.5-wh*0.5)*vec2f(1.,-1.);
    var ray=vec3f(pt.x*p[1].y,1.,pt.y*p[1].y);
    if p[1].x>0. {
        let a=pt.x*6.283185307/wh.x;
        let b=pt.y*3.141592654/wh.y;
        ray=vec3f(sin(a)*cos(b),cos(a)*cos(b),sin(b));
    } else if p[18].w>0. {
        let k=p[18].w;
        if p[20].z>0. {
            let xy=2.*pt/wh;
            let u=xy.x*xy.x;
            let v=xy.y*xy.y;
            let scale=1.+p[20].z*(vec2f(0.078,0.040)-vec2f(0.258,0.082)*v+
                vec2f(0.034,0.029)*v*v+u*(vec2f(0.112,0.019)*v-vec2f(0.041,0.029)));
            ray=vec3f(ray.x*scale.x,1.,ray.z*scale.y);
        }
        let r2=dot(ray.xz,ray.xz);
        let d=(k+sqrt(1.+(1.-k*k)*r2))/(1.+r2);
        ray=vec3f(ray.x*d,d-k,ray.z*d);
    }
    let center=matrix(2u)*ray;
    if p[24].w==0. {return sample_body(normalize(center));}
    let step=(matrix(24u)*ray)*0.2;
    var total=vec3f(0.);
    for(var i=-2;i<=2;i++){
        total+=sample_body(normalize(center+step*f32(i)));
    }
    return total*0.2;
}
fn sample_body(body:vec3f)->vec3f{
    let projection=p[23].w;
    if projection!=0. {
        var uv=vec2f(0.);
        if projection<0.{
            uv=vec2f(atan2(body.x,body.y)/6.283185307,-asin(clamp(body.z,-1.,1.))/3.141592654)+0.5;
        }else{
            if body.y<=0. {return grade(vec3f(0.));}
            uv=vec2f(body.x,-body.z*projection)/(body.y*2.3835073)+0.5;
            if any(uv<vec2f(0.)) || any(uv>vec2f(1.)) {return grade(vec3f(0.));}
        }
        let j=select(0u,1u,uv.x>=0.5);
        return grade(sample_at(j,vec2f(2.*uv.x-f32(j),uv.y)));
    }
    // Outside the warp band, flow assigns exactly one lens at full
    // weight. Skip the overlap search and blending for the main image.
    if p[1].z>0. && abs(body.y)>=0.19 {
        let j=select(0u,1u,body.y>0.);
        let d=normalize(matrix(5u+j*3u)*body);
        if d.z < -0.075 {return grade(vec3f(0.));}
        return grade(sample_lens(j,d,atan2(length(d.xy),d.z)));
    }
    var offset=vec3f(0.);var seam=0.;var bias=0.;
    if p[1].z>0. {
        let pos=(atan2(body.z,body.x)/6.283185307+1.)*p[1].z;
        let i=u32(pos);let n=u32(p[1].z);
        // The flow ring always has a power-of-two sample count.
        let mask=n-1u;
        let correction=mix(field[i&mask],field[(i+1u)&mask],fract(pos));
        let falloff=smoothstep(0.,0.15,0.19-abs(body.y));
        offset=vec3f(-body.z*correction.z,correction.x,body.x*correction.z)*falloff;
        seam=correction.y;
        bias=correction.w*falloff;
        // Flow can still move a ray outside the narrow feather. In that
        // region one lens has unit weight and the other has zero weight.
        if abs(body.y-seam)>=0.00625 {
            let j=select(0u,1u,body.y>seam);
            let sign_y=2.*f32(j)-1.;
            let d=normalize(matrix(5u+j*3u)*(body+sign_y*offset));
            if d.z < -0.075 {return grade(vec3f(0.));}
            return grade(sample_lens(j,d,atan2(length(d.xy),d.z))+vec3f(sign_y*bias));
        }
    }
    var sum=vec3f(0.);var weight=0.;
    for(var j=0u;j<2u;j++){
        let sign_y=2.*f32(j)-1.;
        var a=1.;
        if p[1].z>0. {
            a=smoothstep(-0.00625,0.00625,(body.y-seam)*sign_y);
            if a==0. {continue;}
        }
        let d=normalize(matrix(5u+j*3u)*(body+sign_y*offset));
        if d.z < -0.075 {continue;}
        let angle=atan2(length(d.xy),d.z);
        if p[1].z<=0. {a=smoothstep(-0.054,0.054,1.570796327-angle);}
        if a>0. {sum+=a*(sample_lens(j,d,angle)+vec3f(sign_y*bias));weight+=a;}
    }
    return grade(sum/max(weight,1e-6));
}
@compute @workgroup_size(8,8)
fn render(@builtin(global_invocation_id) id:vec3u){
    // Independent RGBA8 pixels use contiguous stores and keep one
    // sample live per lane. RGB48 still needs aligned pairs.
    if p[0].w==0. {
        if id.x<u32(p[0].x) && id.y<u32(p[0].y) {
            dst[id.y*u32(p[0].x)+id.x]=pack4x8unorm(vec4f(pixel(id.x,id.y),1.));
        }
        return;
    }
    let x=id.x*2u;
    if x>=u32(p[0].x)||id.y>=u32(p[0].y){return;}
    let i=id.y*u32(p[0].x)+x;
    let a=pixel(x,id.y);let b=pixel(x+1u,id.y);
    let j=(i/2u)*3u;
    dst[j]=pack2x16unorm(a.xy);dst[j+1u]=pack2x16unorm(vec2f(a.z,b.x));dst[j+2u]=pack2x16unorm(b.yz);
}

// Each group covers 64 x 2 pixels. A halo column supplies the left neighbor for a
// horizontal [1 2 1] prefilter. Average the two rows vertically.
var<workgroup> yuv:array<vec3f,130>;
fn horizontal(i:u32)->vec2f{
    return yuv[i-1u].yz+2.*yuv[i].yz+yuv[i+1u].yz;
}
fn chroma(i:u32)->vec2f{
    return (horizontal(i)+horizontal(i+65u))*0.125;
}
fn pack10(v:vec2f)->u32{
    let q=vec2u(round(v*4.));
    return (q.x<<6u)|(q.y<<22u);
}
fn pack8(v:vec4f)->u32{
    return pack4x8unorm(v/255.);
}
@compute @workgroup_size(65,2)
fn video(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_id) local:vec3u,@builtin(local_invocation_index) k:u32){
    let id=vec2u(max(group.x*64u+local.x,1u)-1u,group.y*2u+local.y);
    let w=u32(p[0].x);
    let h=u32(p[0].y);
    let valid=id.x<w && id.y<h;
    if valid {
        let rgb=saturate(pixel(id.x,id.y));
        let y=dot(rgb,vec3f(0.2126,0.7152,0.0722));
        yuv[k]=vec3f(16.+219.*y,128.+(rgb.b-y)*(112./0.9278),128.+(rgb.r-y)*(112./0.7874));
    }
    workgroupBarrier();
    if !valid || local.x==0u {return;}
    let pos=id.y*w+id.x;
    let uv=w*h+id.y/2u*w+id.x;
    if p[23].z>0. {
        if (id.x&1u)!=0u {return;}
        dst[pos/2u]=pack10(vec2f(yuv[k].x,yuv[k+1u].x));
        if (id.y&1u)==0u {dst[uv/2u]=pack10(chroma(k));}
    }else{
        if (id.x&3u)!=0u {return;}
        dst[pos/4u]=pack8(vec4f(yuv[k].x,yuv[k+1u].x,yuv[k+2u].x,yuv[k+3u].x));
        if (id.y&1u)==0u {dst[uv/4u]=pack8(vec4f(chroma(k),chroma(k+2u)));}
    }
}
