// The packed input layouts match FFmpeg rgb24 and rgb48le. A thread owns
// two adjacent output pixels, keeping 48-bit writes word-aligned.
@group(0) @binding(0) var<storage,read> src:array<u32>;
@group(0) @binding(1) var<storage,read_write> dst:array<u32>;
@group(0) @binding(2) var<storage,read> p:array<vec4f>;
@group(0) @binding(3) var<storage,read> lut:array<vec4f>;
@group(0) @binding(4) var<storage,read> field:array<f32>;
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
fn sample_lens(j:u32,d:vec3f,angle:f32)->vec3f{
    let n=p[0].z;
    let i=11u+j*3u;
    let a=p[i];let k=p[i+1u];let x=angle*angle;
    let r=angle*(1.+x*(k.x+x*(k.y+x*(k.z+x*(k.w+x*p[i+2u].x)))));
    let uv=a.zw+a.xy*d.xy*r/max(length(d.xy),1e-8);
    let pt=clamp(uv*n-0.5,vec2f(0.),vec2f(n-1.001));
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
        color=mix(color,mix(lut_plane(i,n,f),lut_plane(i+n*n,n,f),f.z),p[1].w);
    }
    color=(color*p[17].xyz-0.45)*p[17].w+0.45;
    let l=saturate(dot(color,vec3f(0.2126,0.7152,0.0722)));
    let z=1.-l;
    let lum=l+l*z*(z*p[18].y+l*p[18].z)+p[19].x*z*z*z+p[19].y*l*l*l;
    let spread=saturate(max(color.r,max(color.g,color.b))-min(color.r,min(color.g,color.b)));
    let sat=p[18].x*(1.+p[19].w*(1.-spread));
    let axis=vec3f(0.57735026);
    let v=color-l;
    let chroma=v*p[20].y+cross(axis,v)*p[20].x+axis*dot(axis,v)*(1.-p[20].y);
    return pow(saturate(chroma*sat+lum),vec3f(p[19].z));
}
fn pixel(x:u32,y:u32)->vec3f{
    let wh=p[0].xy;
    let pt=(vec2f(f32(x),f32(y))+0.5-wh*0.5)*vec2f(1.,-1.);
    var ray=vec3f(pt.x*p[1].y,1.,pt.y*p[1].y);
    if p[1].x>0. {
        let a=pt.x*6.283185307/wh.x;
        let b=pt.y*3.141592654/wh.y;
        ray=vec3f(sin(a)*cos(b),cos(a)*cos(b),sin(b));
    }
    let body=normalize(matrix(2u)*ray);
    var shift=0.;var seam=0.;
    if p[1].z>0. && abs(body.y)<0.19 {
        let pos=(atan2(body.z,body.x)/6.283185307+1.)*p[1].z;
        let i=u32(pos);let n=u32(p[1].z);
        seam=mix(field[n+i%n],field[n+(i+1u)%n],fract(pos));
        shift=mix(field[i%n],field[(i+1u)%n],fract(pos))*smoothstep(0.,0.15,0.19-abs(body.y));
    }
    var sum=vec3f(0.);var weight=0.;
    for(var j=0u;j<2u;j++){
        let sign_y=2.*f32(j)-1.;
        let d=normalize(matrix(5u+j*3u)*(body+vec3f(0.,sign_y*shift,0.)));
        if d.z < -0.075 {continue;}
        let angle=atan2(length(d.xy),d.z);
        var a=smoothstep(-0.054,0.054,1.570796327-angle);
        if p[1].z>0. && abs(body.y)<0.05 {
            a=smoothstep(-0.00625,0.00625,(body.y-seam)*sign_y);
        }
        if a>0. {sum+=a*sample_lens(j,d,angle);weight+=a;}
    }
    return grade(sum/max(weight,1e-6));
}
@compute @workgroup_size(8,8)
fn render(@builtin(global_invocation_id) id:vec3u){
    let x=id.x*2u;
    if x>=u32(p[0].x)||id.y>=u32(p[0].y){return;}
    let i=id.y*u32(p[0].x)+x;
    let a=pixel(x,id.y);let b=pixel(x+1u,id.y);
    if p[0].w>0.{
        let j=(i/2u)*3u;
        dst[j]=pack2x16unorm(a.xy);dst[j+1u]=pack2x16unorm(vec2f(a.z,b.x));dst[j+2u]=pack2x16unorm(b.yz);
    }else{
        dst[i]=pack4x8unorm(vec4f(a,1.));dst[i+1u]=pack4x8unorm(vec4f(b,1.));
    }
}
