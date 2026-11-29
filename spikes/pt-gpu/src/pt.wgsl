struct Params { sample:u32,width:u32,height:u32,pad:u32 }
@group(0) @binding(0) var<storage,read_write> film:array<vec4f>;
@group(0) @binding(1) var<uniform> params:Params;
fn rng(s:ptr<function,u32>)->f32 {*s=(*s)*1664525u+1013904223u;return f32((*s)>>8u)/16777216.;}
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id:vec3u){
 if id.x>=params.width*params.height{return;}
 var seed=id.x*747796405u+params.sample*2891336453u+17u;
 let x=(f32(id.x%params.width)+rng(&seed))/f32(params.width);
 let y=(f32(id.x/params.width)+rng(&seed))/f32(params.height);
 var o=vec3f(0.,-3.,1.);var d=normalize(vec3f((x-0.5)*1.6,2.,(0.5-y)*1.2));
 var throughput=vec3f(1.);var light=vec3f(0.);
 for(var bounce=0u;bounce<6u;bounce++) {
 var best=1e30;var normal=vec3f(0.);var albedo=vec3f(0.75);var emissive=false;
 for(var plane=0u;plane<5u;plane++){
 var axis=0u;var value=-1.;var n=vec3f(1.,0.,0.);var color=vec3f(0.75,0.1,0.1);
 if plane==1u {value=1.;n=-n;color=vec3f(0.1,0.75,0.1);}
 if plane==2u {axis=1u;value=1.;n=vec3f(0.,-1.,0.);color=vec3f(0.75);}
 if plane>=3u {axis=2u;value=f32(plane-3u)*2.;n=vec3f(0.,0.,select(1.,-1.,plane==4u));color=vec3f(0.75);}
 let t=(value-o[axis])/d[axis];let p=o+t*d;
 if t>0.0001 && t<best && abs(p.x)<=1.00001 && p.y>=-1.00001 && p.y<=1.00001 && p.z>=-0.00001 && p.z<=2.00001 {
 best=t;normal=n;albedo=color;emissive=plane==4u && abs(p.x)<0.35 && abs(p.y)<0.35;
 }}
 if best==1e30 {break;}if emissive {light+=throughput*12.;break;}
 o+=best*d+normal*0.0002;throughput*=albedo;
 let u=rng(&seed);let phi=6.28318530718*rng(&seed);let tangent=normalize(cross(select(vec3f(0.,0.,1.),vec3f(0.,1.,0.),abs(normal.z)>0.9),normal));
 d=tangent*(sqrt(u)*cos(phi))+cross(normal,tangent)*(sqrt(u)*sin(phi))+normal*sqrt(1.-u);
 }
 film[id.x]+=vec4f(light,1.);
}
