struct Tri { a:vec4f,b:vec4f,c:vec4f }
struct Node { lo:vec3f,left:u32,hi:vec3f,count:u32 }
struct Ray { o:vec4f,d:vec4f }
@group(0) @binding(0) var<storage,read> ts:array<Tri>;
@group(0) @binding(1) var<storage,read> ns:array<Node>;
@group(0) @binding(2) var<storage,read> rays:array<Ray>;
@group(0) @binding(3) var<storage,read_write> hits:array<f32>;
fn triangle(t:Tri,r:Ray)->f32 {
 let e=t.b.xyz-t.a.xyz;let f=t.c.xyz-t.a.xyz;let p=cross(r.d.xyz,f);let det=dot(e,p);
 if abs(det)<1e-7{return 1e30;}
 let q=r.o.xyz-t.a.xyz;let u=dot(q,p)/det;let c=cross(q,e);let v=dot(r.d.xyz,c)/det;let d=dot(f,c)/det;
 if u>=0. && v>=0. && u+v<=1. && d>1e-4{return d;}return 1e30;
}
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id:vec3u){
 if id.x>=arrayLength(&rays){return;}let ray=rays[id.x];var closest=1e30;
 var stack:array<u32,64>;var top=1u;stack[0]=0u;
 loop {if top==0u {break;}top-=1u;let n=ns[stack[top]];
 let aa=(n.lo-ray.o.xyz)/ray.d.xyz;let bb=(n.hi-ray.o.xyz)/ray.d.xyz;
 let near=min(aa,bb);let far=max(aa,bb);
 if max(max(near.x,near.y),max(near.z,0.))>min(min(far.x,far.y),min(far.z,closest)){continue;}
 if (n.count & 0x80000000u)!=0u {stack[top]=n.left;stack[top+1u]=n.count & 0x7fffffffu;top+=2u;}
 else {for(var i=0u;i<n.count;i++){closest=min(closest,triangle(ts[n.left+i],ray));}}
 }hits[id.x]=closest;
}
