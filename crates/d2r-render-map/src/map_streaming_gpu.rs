//! Same-device encoded-window upload backend. Upload completion is NOT drawable
//! admission. Original shader/current-frame/coverage integration remains HOLD.
use d2r_map::{
    renderer_prep::{
        self as src,ByteView,PreparedToken,RendererPrepared
    }
    ,streaming::Window,streaming_runtime::{
        self as rt,QueueIdentity,RenderQueue,UploadBudget
    }
}
;
use std::{
    collections::{
        BTreeMap,VecDeque
    }
    ,sync::{
        Arc,Weak,Mutex,OnceLock,atomic::{
            AtomicBool,AtomicU8,AtomicU64,AtomicUsize,Ordering
        }
    }
    ,thread,time::Duration
}
;
use crate::host_jobs::upload_epoch::Owner as UploadOwner;
fn bad(s:impl Into<String>)->rt::Error{
    rt::Error::Worker(s.into())
}
type Result<T>=rt::Result<T>;
fn same_owner<T>(local:&Arc<T>,token:&Arc<T>)->Result<()>{if !Arc::ptr_eq(local,token){return Err(bad("foreign actual device/queue ownership"));}Ok(())}

/// The validated maximum of `Limits::batch_copies` (was 64).
/// Stages are small (16-43 KB per copy in run 82turnB); the frame budget's bytes and time still
/// bound every poll.
pub const MAX_BATCH_COPIES:usize=256;
pub const MAX_UPLOAD_WINDOWS: usize = 64;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Limits{
    pub destination_bytes:u64,pub staging_bytes:u64,pub resources:usize,pub windows:usize,pub chunk_bytes:u64,pub batch_copies:usize,pub copy_estimate_ns:u64
}
impl Limits{
    fn check(self)->Result<()>{
        if self.destination_bytes==0||self.staging_bytes==0||self.resources==0||self.resources>65536||self.windows==0||self.windows>MAX_UPLOAD_WINDOWS||self.chunk_bytes<256||self.chunk_bytes>16*1024*1024||self.chunk_bytes>self.staging_bytes/2||self.batch_copies==0||self.batch_copies>MAX_BATCH_COPIES||self.copy_estimate_ns==0{
            return Err(bad("bounded upload limits"));
        }
        Ok(())
    }

    fn for_retained_app(self, requested: Self) -> Result<Self> {
        requested.check()?;
        let physical = Self { resources: self.resources, windows: self.windows, ..requested };
        if physical != self {
            return Err(bad("app upload configuration changed between hosts"));
        }
        Ok(self)
    }
}
/// Which original source draw domains a queue uploads. Upload completion is still
/// not draw admission; each scope names only the resources its admitted stage
/// domain consumes, never replacement or substitute data.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum UploadScope{
    /// Every packet/model/foliage/grass resource of the window (832/840 behavior).
    CompleteWindow,
    /// Only the SourceBank terrain mesh: raw28 vertices, IB, 28-root bank and
    /// its original texture bindings. Model/foliage/grass domains stay unuploaded.
    OriginalTerrainDomain,
    /// The SourceBank terrain mesh plus every SourceBank Standard model
    /// (raw20 vertices, IB, 28-root bank, texture bindings). Foliage23 and grass
    /// stay unuploaded.
    OriginalTerrainAndStandardDomain,
    /// Terrain and Standard (packet 0) plus every Foliage23 (packet 1) mesh with
    /// its bindings. Grass inputs stay unuploaded (the grass runtime uploads its
    /// own placement inputs and atlas).
    OriginalTerrainStandardFoliageDomain,
}
/// # Safety
/// The actual device owner must report all uncaptured validation/OOM errors and
/// device loss here. No default always-healthy implementation exists. Do not
/// replace an application's error callback to install this uploader. Checks must
/// be cheap/nonblocking, and errors stay sticky for that device generation.
pub unsafe trait DeviceHealth:Send+Sync{
    fn check(&self)->Result<()>;
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord)]
pub enum BufferRole{
    Vertex,Index,ConstantBank,Points,GrassConstants,GrassTriangles,GrassWind
}
#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord)]
pub enum Key{
    Buffer([u8;
    32],BufferRole,u64),Texture(String)
}
#[derive(Clone)]
enum Data{
    Buffer{
        _source:ByteView,role:BufferRole
    }
    ,Texture{
        descriptor:src::TextureDescriptor,_sources:Vec<ByteView>
    }
    ,
    // b3ring S1b: a GPU-resident terrain ring texture (packet slot 35/36 declared with 0
    // bytes), bound from the terrain compute registry by payload identity; no copies.
    Resident{
        descriptor:src::TextureDescriptor,id:[u8;32]
    }
}
#[derive(Clone)]
struct ResourcePlan{
    key:Key,data:Data,bytes:u64,copies:Vec<CopyPlan>
}
#[derive(Clone)]
enum Destination{
    Buffer{
        offset:u64
    }
    ,Texture{
        mip:u32,origin:[u32;
        3],extent:[u32;
        3]
    }
}
#[derive(Clone)]
struct CopyPlan{
    view:ByteView,source_offset:u64,row_bytes:u32,rows:u32,pitch:u32,source_bytes:u64,staging_bytes:u64,destination:Destination
}
#[derive(Clone,Debug)]
pub struct BindingFact{
    pub packet:usize,pub mesh:usize,pub slot:u32,pub header:Option<[u32;
    8]>,pub stage:src::BindingStage,pub texture_identity:String,pub reserved_source_asset:bool
}
#[derive(Clone,Debug)]
pub struct ProgramRequirement{
    pub family:String,pub source_program_sha256:Option<[u8;
    32]>
}
fn packet_program_family(profile: src::Profile) -> String {
    let name = match profile {
        src::Profile::SourceBank => "SourceBank45",
        src::Profile::SourceFoliage => "SourceFoliage23",
    };
    format!("{name} original packet shader factory/current-frame policy")
}

#[test]
fn packet_program_family_keeps_profile_labels() {
    assert_eq!(packet_program_family(src::Profile::SourceBank), "SourceBank45 original packet shader factory/current-frame policy");
    assert_eq!(packet_program_family(src::Profile::SourceFoliage), "SourceFoliage23 original packet shader factory/current-frame policy");
}

pub struct UploadPlan{
    source:RendererPrepared,resources:Vec<ResourcePlan>,pub bindings:Vec<BindingFact>,pub programs:Vec<ProgramRequirement>,pub destination_bytes:u64,pub copies:usize
}
/// The upload key of a source buffer view, the one function the upload plan, the draw
/// recipe ([`crate::map_draw::SourceRecipe`]) and the 878/933/1129 binders use, so a required key always names
/// the planned resource. mesh (user decision 2026-12-09: mesh-id comparison only, no content hash on load):
/// a model draw's vertex rows, index rows and constant bank are named by the 64-bit keys the packet stored at
/// emit (equal keys share one buffer in this process-wide store, across windows and stages); every other view
/// (terrain, points, grass, wind, a packet without stored keys) by the backing identity of its view. No byte
/// is read.
pub fn buffer_key(v:&ByteView,role:BufferRole)->Result<Key>{
    Ok(Key::Buffer(v.upload_identity()?,role,v.len()))
}
fn align(n:u64,a:u64)->Result<u64>{
    n.checked_add(a-1).map(|n|n/a*a).ok_or_else(||bad("upload size overflow"))
}
fn format(f:src::TextureFormat)->(wgpu::TextureFormat,u32,u32){
    use src::TextureFormat::*;
    match f{
        Rgba32Float=>(wgpu::TextureFormat::Rgba32Float,1,16),Rgba16Float=>(wgpu::TextureFormat::Rgba16Float,1,8),Rgba8Unorm=>(wgpu::TextureFormat::Rgba8Unorm,1,4),Rgba8Srgb=>(wgpu::TextureFormat::Rgba8UnormSrgb,1,4),Bc3Unorm=>(wgpu::TextureFormat::Bc3RgbaUnorm,4,16),Bc3Srgb=>(wgpu::TextureFormat::Bc3RgbaUnormSrgb,4,16),Bc4Unorm=>(wgpu::TextureFormat::Bc4RUnorm,4,8),Bc6hUf16=>(wgpu::TextureFormat::Bc6hRgbUfloat,4,16),R32Float=>(wgpu::TextureFormat::R32Float,1,4)
    }
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct TextureCopyLayout{
    pub mip:u32,pub layer:u32,pub slice:u32,pub width:u32,pub height:u32,pub row_bytes:u32,pub block_rows:u32,pub pitch:u32,pub bytes:u64
}
/// Pure source-footprint proof. BC copy extents are rounded to block footprints;
/// logical texture descriptors and all original mip blocks remain unchanged.
pub fn texture_layout(d:src::TextureDescriptor)->Result<Vec<TextureCopyLayout>>{
    if d.width==0||d.width>16384||d.height==0||d.height>16384||d.layers==0||d.layers>2048||d.mips==0||d.mips>15||d.sample_count!=1||d.sample_quality!=0||d.resource_flags!=0||d.most_detailed_mip!=0||d.first_array_slice!=0||d.plane_slice!=0||d.min_lod_clamp_bits!=0{
        return Err(bad("unsupported original texture descriptor"));
    }
    let(_,block,bytes)=format(d.format);
    let mut out=Vec::new();
    let layers=if d.dimension==src::ResourceDimension::Texture3d{
        1
    }
    else{
        d.layers
    }
    ;
    for layer in 0..layers{
        for mip in 0..d.mips{
            let w=(d.width>>mip).max(1);
            let h=(d.height>>mip).max(1);
            let row=w.div_ceil(block).checked_mul(bytes).ok_or_else(||bad("texture row overflow"))?;
            let rows=h.div_ceil(block);
            let depth=if d.dimension==src::ResourceDimension::Texture3d{
                (d.layers>>mip).max(1)
            }
            else{
                1
            }
            ;
            for slice in 0..depth{
                if out.len()>=65536{
                    return Err(bad("texture layout metadata bound"));
                }
                out.push(TextureCopyLayout{
                    mip,layer,slice,width:w.div_ceil(block)*block,height:rows*block,row_bytes:row,block_rows:rows,pitch:align(row as u64,256)? as u32,bytes:row as u64*rows as u64
                }
                );
            }
        }
    }
    Ok(out)
}
impl UploadPlan{
    /// Background-only: enumerates/hashes source data and plans every exact mip.
    pub fn build(source:RendererPrepared,limits:Limits)->Result<Self>{
        Self::build_scoped(source,limits,UploadScope::CompleteWindow)
    }
    /// Background-only; identical planning restricted to one source domain scope.
    pub fn build_scoped(source:RendererPrepared,limits:Limits,scope:UploadScope)->Result<Self>{
        limits.check()?;
        source.check()?;
        let mut map=BTreeMap::new();
        let mut bindings=Vec::new();
        let mut programs=Vec::new();
        fn buffer(map:&mut BTreeMap<Key,ResourcePlan>,v:&ByteView,role:BufferRole,limits:Limits)->Result<()>{
            if v.is_empty(){
                return Ok(());
            }
            let key=buffer_key(v,role)?;
            if map.contains_key(&key){
                return Ok(());
            }
            if map.len()>=limits.resources{
                return Err(bad("resource metadata bound"));
            }
            let available=262144usize.saturating_sub(map.values().map(|r|r.copies.len()).sum());
            let size=align(v.len(),4)?;
            let mut copies=Vec::new();
            let mut offset=0;
            while offset<size{
                if copies.len()>=available{
                    return Err(bad("copy metadata bound"));
                }
                let n=(size-offset).min(limits.chunk_bytes/4*4);
                copies.push(CopyPlan{
                    view:v.clone(),source_offset:offset,row_bytes:n as u32,rows:1,pitch:n as u32,source_bytes:n.min(v.len().saturating_sub(offset)),staging_bytes:n,destination:Destination::Buffer{
                        offset
                    }
                }
                );
                offset+=n;
            }
            map.insert(key.clone(),ResourcePlan{
                key,data:Data::Buffer{
                    _source:v.clone(),role
                }
                ,bytes:size,copies
            }
            );
            Ok(())
        }
        fn texture(map:&mut BTreeMap<Key,ResourcePlan>,t:&src::Texture,limits:Limits)->Result<()>{
            let key=Key::Texture(t.identity().into());
            if map.contains_key(&key){
                return Ok(());
            }
            if map.len()>=limits.resources{
                return Err(bad("resource metadata bound"));
            }
            let available=262144usize.saturating_sub(map.values().map(|r|r.copies.len()).sum());
            let d=t.descriptor();
            // b3ring S1b: a resident ring slot has no bytes to copy.
            if t.declaration()["bytes"].as_u64()==Some(0){
                let hex=t.declaration()["payloadSHA256"].as_str().ok_or_else(||bad("resident payload identity"))?;
                let mut id=[0u8;32];
                if hex.len()!=64{return Err(bad("resident payload identity"));}
                for (i,b) in id.iter_mut().enumerate(){*b=u8::from_str_radix(&hex[2*i..2*i+2],16).map_err(|_|bad("resident payload identity"))?;}
                map.insert(key.clone(),ResourcePlan{key,data:Data::Resident{descriptor:d,id},bytes:0,copies:Vec::new()});
                return Ok(());
            }
            let layout=texture_layout(d)?;
            let views=t.subresources();
            let expected=if d.dimension==src::ResourceDimension::Texture3d{
                d.mips
            }
            else{
                d.layers*d.mips
            }
            ;
            if views.len()!=expected as usize{
                return Err(bad("complete original mip/layer views"));
            }
            let mut copies=Vec::new();
            let mut total=0;
            for l in layout{
                let i=if d.dimension==src::ResourceDimension::Texture3d{
                    l.mip
                }
                else{
                    l.layer*d.mips+l.mip
                }
                as usize;
                let v=&views[i];
                let depth_offset=if d.dimension==src::ResourceDimension::Texture3d{
                    l.slice as u64*l.bytes
                }
                else{
                    0
                }
                ;
                let expected_depth=if d.dimension==src::ResourceDimension::Texture3d{
                    (d.layers>>l.mip).max(1)
                }
                else{
                    1
                }
                ;
                if v.len()!=l.bytes*expected_depth as u64{
                    return Err(bad("original texture payload span"));
                }
                let rows_per=(limits.chunk_bytes/l.pitch as u64).min(l.block_rows as u64)as u32;
                if rows_per==0{
                    return Err(bad("one padded source row exceeds chunk cap"));
                }
                let block=format(d.format).1;
                let mut row=0;
                while row<l.block_rows{
                    if copies.len()>=available{
                        return Err(bad("copy metadata bound"));
                    }
                    let rows=(l.block_rows-row).min(rows_per);
                    let n=l.pitch as u64*rows as u64;
                    copies.push(CopyPlan{
                        view:v.clone(),source_offset:depth_offset+row as u64*l.row_bytes as u64,row_bytes:l.row_bytes,rows,pitch:l.pitch,source_bytes:l.row_bytes as u64*rows as u64,staging_bytes:n,destination:Destination::Texture{
                            mip:l.mip,origin:[0,row*block,if d.dimension==src::ResourceDimension::Texture3d{
                                l.slice
                            }
                            else{
                                l.layer
                            }
                            ],extent:[l.width,rows*block,1]
                        }
                    }
                    );
                    row+=rows;
                }
                total+=l.bytes;
            }
            map.insert(key.clone(),ResourcePlan{
                key,data:Data::Texture{
                    descriptor:d,_sources:views.to_vec()
                }
                ,bytes:total,copies
            }
            );
            Ok(())
        }
        fn mesh(map:&mut BTreeMap<Key,ResourcePlan>,m:&src::Mesh,p:usize,n:usize,b:&mut Vec<BindingFact>,l:Limits)->Result<()>{
            buffer(map,m.vertices(),BufferRole::Vertex,l)?;
            buffer(map,m.indices(),BufferRole::Index,l)?;
            buffer(map,m.constants(),BufferRole::ConstantBank,l)?;
            for binding in m.bindings(){
                if b.len()>=65536{
                    return Err(bad("binding metadata bound"));
                }
                texture(map,binding.texture(),l)?;
                b.push(BindingFact{
                    packet:p,mesh:n,slot:binding.slot(),header:binding.header(),stage:binding.stage(),texture_identity:binding.texture().identity().into(),reserved_source_asset:binding.texture().reserved_asset()
                }
                );
            }
            Ok(())
        }
        if matches!(scope,UploadScope::OriginalTerrainDomain|UploadScope::OriginalTerrainAndStandardDomain|UploadScope::OriginalTerrainStandardFoliageDomain){
            let packet=source.packet(0)?;
            if packet.profile()!=src::Profile::SourceBank{
                return Err(bad("terrain scope requires the SourceBank45 packet"));
            }
            programs.push(ProgramRequirement{
                family:"SourceBank45 original Terrain VS/HS/DS/PS (composed factor-1 prefix)".into(),source_program_sha256:None
            }
            );
            mesh(&mut map,packet.terrain(),0,0,&mut bindings,limits)?;
            if scope!=UploadScope::OriginalTerrainDomain{
                programs.push(ProgramRequirement{
                    family:"SourceBank45 original Standard VS/PS (qualified Standard668 payloads)".into(),source_program_sha256:None
                }
                );
                for(n,m)in packet.models().iter().enumerate(){
                    mesh(&mut map,m,0,n+1,&mut bindings,limits)?;
                }
            }
            if scope==UploadScope::OriginalTerrainStandardFoliageDomain{
                let foliage=source.packet(1)?;
                if foliage.profile()!=src::Profile::SourceFoliage{
                    return Err(bad("foliage scope requires the SourceFoliage23 packet"));
                }
                programs.push(ProgramRequirement{
                    family:"SourceFoliage23 original Foliage VS/PS (880)".into(),source_program_sha256:None
                }
                );
                mesh(&mut map,foliage.terrain(),1,0,&mut bindings,limits)?;
                for(n,m)in foliage.models().iter().enumerate(){
                    mesh(&mut map,m,1,n+1,&mut bindings,limits)?;
                }
                buffer(&mut map,foliage.points(),BufferRole::Points,limits)?;
            }
            return Self::finish(source,map,bindings,programs,limits);
        }
        for p in 0..2{
            let packet=source.packet(p)?;
            programs.push(ProgramRequirement{
                family:packet_program_family(packet.profile()),source_program_sha256:None
            }
            );
            mesh(&mut map,packet.terrain(),p,0,&mut bindings,limits)?;
            for(n,m)in packet.models().iter().enumerate(){
                mesh(&mut map,m,p,n+1,&mut bindings,limits)?;
            }
            buffer(&mut map,packet.points(),BufferRole::Points,limits)?;
        }
        let grass=source.grass()?;
        for v in grass.constants(){
            buffer(&mut map,v,BufferRole::GrassConstants,limits)?;
        }
        buffer(&mut map,grass.triangles(),BufferRole::GrassTriangles,limits)?;
        buffer(&mut map,grass.wind(),BufferRole::GrassWind,limits)?;
        for b in grass.inputs(){
            if bindings.len()>=65536{
                return Err(bad("binding metadata bound"));
            }
            texture(&mut map,b.texture(),limits)?;
            bindings.push(BindingFact{
                packet:2,mesh:0,slot:b.slot(),header:b.header(),stage:b.stage(),texture_identity:b.texture().identity().into(),reserved_source_asset:b.texture().reserved_asset()
            }
            );
        }
        texture(&mut map,grass.atlas(),limits)?;
        for(f,v)in[("original grass compute",grass.compute_shader()),("original grass vertex",grass.vertex_shader())]{
            programs.push(ProgramRequirement{
                family:f.into(),source_program_sha256:Some(v.sha256()?)
            }
            );
        }
        Self::finish(source,map,bindings,programs,limits)
    }
    fn finish(source:RendererPrepared,map:BTreeMap<Key,ResourcePlan>,bindings:Vec<BindingFact>,programs:Vec<ProgramRequirement>,limits:Limits)->Result<Self>{
        if map.len()>limits.resources||bindings.len()>65536{
            return Err(bad("upload plan metadata/resource bound"));
        }
        let mut bytes=0u64;
        let mut count=0usize;
        for r in map.values(){
            bytes=bytes.checked_add(r.bytes).ok_or_else(||bad("destination total overflow"))?;
            count=count.checked_add(r.copies.len()).ok_or_else(||bad("copy total overflow"))?;
        }
        if bytes>limits.destination_bytes||count>262144{
            return Err(bad("upload plan bytes/copy bound"));
        }
        source.check()?;
        Ok(Self{
            source,resources:map.into_values().collect(),bindings,programs,destination_bytes:bytes,copies:count
        }
        )
    }
    pub fn shares_source(&self,source:&RendererPrepared)->bool{
        self.source.shares_bundle(source)
    }
    pub fn resource_count(&self)->usize{
        self.resources.len()
    }
}
#[derive(Default,Clone,Copy,Debug)]
pub struct Accounting{
    pub destination_reserved:u64,pub staging_reserved:u64,pub destination_entries:usize,pub peak_destination:u64,pub peak_staging:u64
}
struct Ledger{
    limits:Limits,state:Mutex<Accounting>
}
struct Charge{
    ledger:Arc<Ledger>,bytes:u64,staging:bool
}
impl Ledger{
    fn try_reserve(self:&Arc<Self>,bytes:u64,staging:bool)->Result<Option<Charge>>{
        let mut s=self.state.lock().map_err(|_|bad("upload ledger poisoned"))?;
        if staging{
            if bytes>self.limits.staging_bytes.saturating_sub(s.staging_reserved){
                return Ok(None);
            }
            s.staging_reserved+=bytes;
            s.peak_staging=s.peak_staging.max(s.staging_reserved);
        }
        else{
            if bytes>self.limits.destination_bytes.saturating_sub(s.destination_reserved)||s.destination_entries>=self.limits.resources{
                return Ok(None);
            }
            s.destination_reserved+=bytes;
            s.destination_entries+=1;
            s.peak_destination=s.peak_destination.max(s.destination_reserved);
        }
        Ok(Some(Charge{
            ledger:self.clone(),bytes,staging
        }
        ))
    }
    #[cfg(test)] fn reserve(self:&Arc<Self>,bytes:u64,staging:bool)->Result<Charge>{
        self.try_reserve(bytes,staging)?.ok_or_else(||bad("budget busy"))
    }
}
impl Drop for Charge{
    fn drop(&mut self){
        if let Ok(mut s)=self.ledger.state.lock(){
            if self.staging{
                s.staging_reserved-=self.bytes;
            }
            else{
                s.destination_reserved-=self.bytes;
                s.destination_entries-=1;
            }
        }
    }
}
#[derive(Clone)]
pub enum Raw{
    Buffer(BufferRange),Texture(wgpu::Texture)
}
/// 900c: one store buffer as the exact range a consumer binds: a sub-allocation
/// of a large arena buffer (offset aligned to [`ARENA_ALIGN`]) or a dedicated
/// buffer (offset 0). `size` is the planned destination size (the source bytes
/// rounded up to 4), i.e. the size of the dedicated buffer the store created
/// before 900c, so every binding covers the same bytes as before.
#[derive(Clone,Debug)]
pub struct BufferRange{
    buffer:wgpu::Buffer,offset:u64,size:u64,arena:bool
}
impl BufferRange{
    /// parts B1.2: `size` bytes at `offset` of a buffer created outside the upload store
    /// (the B1.1 GPU asset cache). Never an arena range: the store does not free it. Use it in
    /// draw bindings only; never put it into a store Asset (pool_return would recycle the
    /// cache's buffer as another window's destination).
    pub fn external(buffer:wgpu::Buffer,offset:u64,size:u64)->Self{
        assert!(offset.checked_add(size).is_some_and(|end|end<=buffer.size()),"external buffer range outside its buffer");
        Self{buffer,offset,size,arena:false}
    }
    pub fn buffer(&self)->&wgpu::Buffer{&self.buffer}
    pub fn offset(&self)->u64{self.offset}
    pub fn size(&self)->u64{self.size}
    pub fn usage(&self)->wgpu::BufferUsages{self.buffer.usage()}
    /// The range's bytes `bounds` (relative to the range start).
    pub fn slice<S:std::ops::RangeBounds<u64>>(&self,bounds:S)->wgpu::BufferSlice<'_>{
        use std::ops::Bound::*;
        let start=match bounds.start_bound(){Included(&n)=>n,Excluded(&n)=>n+1,Unbounded=>0};
        let end=match bounds.end_bound(){Included(&n)=>n+1,Excluded(&n)=>n,Unbounded=>self.size};
        assert!(start<=end&&end<=self.size,"store buffer slice outside its range");
        self.buffer.slice(self.offset+start..self.offset+end)
    }
    /// `size` bytes at `offset` within the range (`None`: to the range end).
    pub fn binding(&self,offset:u64,size:Option<wgpu::BufferSize>)->wgpu::BufferBinding<'_>{
        let n=size.map_or(self.size.saturating_sub(offset),|n|n.get());
        assert!(offset<=self.size&&n<=self.size-offset,"store buffer binding outside its range");
        wgpu::BufferBinding{buffer:&self.buffer,offset:self.offset+offset,size:wgpu::BufferSize::new(n)}
    }
    /// The whole range (as `wgpu::Buffer::as_entire_binding` on the former dedicated buffer).
    pub fn as_entire_binding(&self)->wgpu::BindingResource<'_>{wgpu::BindingResource::Buffer(self.binding(0,None))}
}
/// 900c: sub-allocation alignment: covers min_uniform/storage_buffer_offset_alignment
/// (at most 256 by the WebGPU limits), the index format and COPY_BUFFER_ALIGNMENT.
pub const ARENA_ALIGN:u64=256;
/// Arena buffers of one usage set (the usage the per-role dedicated buffers had).
struct Arena{
    usage:wgpu::BufferUsages,chunk_bytes:u64,chunks:Vec<ArenaChunk>,
    /// 908: chunks the arena keeps even when wholly free (the prewarmed capacity).
    keep:usize
}
struct ArenaChunk{
    buffer:wgpu::Buffer,free:FreeList, reclaim_when_empty:bool
}
impl ArenaChunk{
    fn new(device:&wgpu::Device,usage:wgpu::BufferUsages,bytes:u64)->Self{
        let buffer=device.create_buffer(&wgpu::BufferDescriptor{label:Some("original-map900c-arena"),size:bytes,usage,mapped_at_creation:false});
        Self{buffer,free:FreeList::new(bytes),reclaim_when_empty:false}
    }
    fn best(&self,bytes:u64)->Option<(u64,u64)>{self.free.best(bytes)}
    fn take(&mut self,at:u64,len:u64,bytes:u64)->u64{self.free.take(at,len,bytes)}
    fn give(&mut self,at:u64,len:u64){self.free.give(at,len)}
    fn free_bytes(&self)->u64{self.free.bytes()}
}
/// 900c: free ranges of one arena chunk, offset -> length, coalesced.
#[derive(Debug,PartialEq,Eq)]
pub(crate) struct FreeList(BTreeMap<u64,u64>);
impl FreeList{
    pub(crate) fn new(bytes:u64)->Self{Self(BTreeMap::from([(0,bytes)]))}
    /// Best fit: the smallest free range that holds `bytes` (offset, length).
    pub(crate) fn best(&self,bytes:u64)->Option<(u64,u64)>{self.0.iter().filter(|(_,l)|**l>=bytes).min_by_key(|(_,l)|**l).map(|(o,l)|(*o,*l))}
    /// Takes `bytes` from the start of the free range (`at`, `len`); returns the offset.
    pub(crate) fn take(&mut self,at:u64,len:u64,bytes:u64)->u64{
        self.0.remove(&at);
        if len>bytes{self.0.insert(at+bytes,len-bytes);}
        at
    }
    /// Returns a range, merged with free neighbours.
    pub(crate) fn give(&mut self,mut at:u64,mut len:u64){
        if let Some((&o,&l))=self.0.range(..at).next_back(){if o+l==at{self.0.remove(&o);at=o;len+=l;}}
        if let Some(&l)=self.0.get(&(at+len)){self.0.remove(&(at+len));len+=l;}
        self.0.insert(at,len);
    }
    pub(crate) fn bytes(&self)->u64{self.0.values().sum()}
    pub(crate) fn ranges(&self)->Vec<(u64,u64)>{self.0.iter().map(|(o,l)|(*o,*l)).collect()}
}
impl Arena{
    /// A range of `bytes` (ARENA_ALIGN multiple) from an existing chunk; `None` when no chunk has room.
    fn alloc(&mut self,bytes:u64)->Option<(wgpu::Buffer,u64)>{
        let (c,at,len)=self.chunks.iter().enumerate().filter_map(|(c,k)|k.best(bytes).map(|(o,l)|(c,o,l))).min_by_key(|x|x.2)?;
        let off=self.chunks[c].take(at,len,bytes);
        Some((self.chunks[c].buffer.clone(),off))
    }
    fn free(&mut self,buffer:&wgpu::Buffer,offset:u64,bytes:u64,reclaim:bool)->u64{
        let Some(i)=self.chunks.iter().position(|k|k.buffer==*buffer) else{return 0};
        self.chunks[i].give(offset,bytes);
        // 908: above the prewarmed chunk count, keep at most one wholly free chunk per
        // arena; another is released (streamed windows of varying sizes otherwise
        // ratchet the arena to its peak).
        let size=self.chunks[i].buffer.size();
        self.chunks[i].reclaim_when_empty |= reclaim;
        if self.chunks[i].free_bytes()==size && (self.chunks[i].reclaim_when_empty ||
            (self.chunks.len()>self.keep && self.chunks.iter().filter(|k|k.free_bytes()==k.buffer.size()).count()>1)) {
            drop(self.chunks.swap_remove(i));
            return size;
        }
        0
    }
}
struct Asset{
    owner_epoch: UploadOwner,
    key:Key,
    raw:Mutex<Option<Raw>>,charge:Mutex<Option<Charge>>,store:Arc<Store>,owner:u64,ready:AtomicBool,cancelled:AtomicBool,outstanding:AtomicUsize,queued_all:AtomicBool,
    /// b3ring S1b: the resident ring this texture belongs to (kept alive while bound; never
    /// returned to the upload pool).
    resident:Option<Arc<ResidentKeep>>
}
/// b3ring S1b: the resident ring type (terrain_cache_compute is compiled with `map-display`;
/// without it no resident slot can be bound, so the field stays `None`).
#[cfg(feature="map-display")]
type ResidentKeep=crate::terrain_cache_compute::ResidentRing;
#[cfg(not(feature="map-display"))]
type ResidentKeep=();
impl Drop for Asset{
    fn drop(&mut self){
        let raw=self.raw.get_mut().ok().and_then(Option::take);
        let raw=if self.resident.is_some(){drop(raw);None}else{raw};
        let charge=self.charge.get_mut().ok().and_then(Option::take);
        self.store.cleanup.lock().unwrap().push_back(Cleanup::Asset(raw,charge,self.owner));
    }
}
struct Stage {
    allocation: Arc<StagingAllocation>,
    source_offset: u64,
    asset: Arc<Asset>,
    copy: CopyPlan,
}

struct StagingAllocation {
    buffer: wgpu::Buffer,
    _charge: Charge,
    mapped: AtomicBool,
    pool: Weak<Mutex<Vec<wgpu::Buffer>>>,
    pool_bytes: u64,
}
impl StagingAllocation {
    fn seal(&self) {
        if self.mapped.swap(false, Ordering::AcqRel) { self.buffer.unmap(); }
    }
}
/// Consecutive small ranges share one mapping and one return to the staging pool.
/// All submitted ranges retain the allocation until their individual flights drain.
struct OpenStaging {
    allocation: Arc<StagingAllocation>,
    next: u64,
    capacity: u64,
}
impl Drop for OpenStaging {
    fn drop(&mut self) { self.allocation.seal(); }
}
impl Drop for StagingAllocation {
    /// Re-map for write and return to the pool; wgpu defers the mapping until
    /// every submission that reads this staging buffer has completed.
    fn drop(&mut self){
        self.seal();
        let Some(pool)=self.pool.upgrade() else{return};
        // arrow stagecap: byte bound (not an entry count); a buffer that does not fit is freed here.
        // Buffers already re-mapping count against the bound too (a drained flight
        // drops all its stages at once, each saw the same empty pool and all were re-mapped), and a
        // buffer that does not fit is destroyed now (its flight has drained) instead of when wgpu
        // next maintains the device.
        let (cap,size)=(self.pool_bytes,self.buffer.size());
        let on=stage_pending_on();
        let pending=if on{REMAP_PENDING.load(Ordering::Acquire)}else{0};
        if !self.buffer.usage().contains(wgpu::BufferUsages::MAP_WRITE)||pool.lock().map(|p|!staging_fits_pending(&p,pending,size,cap)).unwrap_or(true){
            if on{self.buffer.destroy();}
            return;
        }
        if on{remap_pending_add(size);}
        let b=self.buffer.clone();let weak=Arc::downgrade(&pool);
        // Checked again at re-map time: other stages may have returned in between.
        self.buffer.slice(..).map_async(wgpu::MapMode::Write,move|r|{
            if on{REMAP_PENDING.fetch_sub(size,Ordering::AcqRel);}
            if r.is_ok(){if let Some(p)=weak.upgrade(){if let Ok(mut p)=p.lock(){if staging_fits(&p,size,cap){p.push(b);return;}}}}
            if on{b.destroy();}
        });
    }
}
/// Staging bytes re-mapping now (counted against the idle pool bound) and the
/// largest such sum seen (one console line per new 64 MiB step).
static REMAP_PENDING:AtomicU64=AtomicU64::new(0);
static REMAP_PEAK:AtomicU64=AtomicU64::new(0);
fn remap_pending_add(size:u64){
    let now=REMAP_PENDING.fetch_add(size,Ordering::AcqRel)+size;
    let old=REMAP_PEAK.fetch_max(now,Ordering::AcqRel);
    if now>old&&now>>26>old>>26{
        println!("stagepend: staging re-map pending peak {:.0} MiB",now as f64/(1u64<<20) as f64);
    }
}
/// ON by default; `D2R_STAGE_PENDING=0` restores the stagecap
/// check against the idle pool only, and wgpu's deferred free.
fn stage_pending_on()->bool{
    static ON:OnceLock<bool>=OnceLock::new();
    *ON.get_or_init(||{
        let on=std::env::var("D2R_STAGE_PENDING").map_or(true,|v|v!="0");
        println!("stagepend: staging buffers re-mapping count against the pool bound, unfit ones destroyed at once {} (D2R_STAGE_PENDING=0 off)",if on{"ON"}else{"OFF"});
        on
    })
}
/// [`staging_fits`] with `pending` bytes already on their way back to the pool.
pub(crate) fn staging_fits_pending(pool:&[wgpu::Buffer],pending:u64,size:u64,cap:u64)->bool{
    pool.iter().map(|b|b.size()).sum::<u64>()+pending+size<=cap
}
// 0: encoded/unsubmitted, 1: submit entered (result unknown), 2: submit
// returned, 3: actual callback complete OR positively unsubmitted failure.
// A timeout/error never advances 1/2 to completed.
#[derive(Default)]
struct Completion(AtomicU8);
impl Completion {
    fn enter_submit(&self){
        self.0.store(1,Ordering::Release);
    }
    fn returned(&self){
        self.0.store(2,Ordering::Release);
    }
    fn callback(&self){
        self.0.store(3,Ordering::Release);
    }
    fn fail_unsubmitted(&self){
        let _=self.0.compare_exchange(0,3,Ordering::AcqRel,Ordering::Acquire);
    }
    fn drained(&self)->bool{
        self.0.load(Ordering::Acquire)==3
    }
}
struct Flight{
    phase:Arc<Completion>,stages:Vec<Stage>
}
struct Work{
    plan:UploadPlan,resource:usize,copy:usize,current:Option<Arc<Asset>>,
    /// loadperf Report 87: resource currently staged by `current`, deferred shared resources
    /// owned by another in-flight window, and resources to retry if their owner is cancelled.
    active_resource:usize,
    shared_pending:Vec<(usize,Arc<Asset>)>,
    retry:VecDeque<usize>,
}
struct Inner{
    /// bank_template P3 (S2): the payload is held only until the upload completes; the token
    /// (no payload) answers every later check and association.
    source:Option<RendererPrepared>,token:PreparedToken,work:Option<Work>,assets:Vec<Arc<Asset>>,stages:VecDeque<Stage>,flights:Vec<Flight>,retire:Vec<Arc<AtomicBool>>,facts:Option<(Vec<BindingFact>,Vec<ProgramRequirement>)>,error:Option<String>,uploaded:bool,
    open_staging: Option<OpenStaging>,
    oldest_stage:Option<std::time::Instant>,
    probe:Probe
}
/// What the background
/// step last did for this window, per-outcome step counts, the owner of a shared or unready
/// resource it waits on, and the frame-thread poll results.
#[derive(Default)]
struct Probe{
    last:&'static str,counts:BTreeMap<&'static str,u64>,steps:u64,last_step:Option<std::time::Instant>,
    wait_owner:u64,wait_cancelled:bool,wait_outstanding:usize,
    polls:u64,polled_copies:u64,budget_refusals:u64,flights_drained:u64,
    /// Wall time in create() / stage() and of whole steps, with maxima.
    create_ns:u64,creates:u64,create_max_ns:u64,stage_ns:u64,stages_timed:u64,stage_max_ns:u64,step_ns:u64,step_max_ns:u64,
    /// The first step of the window and the step that found every copy staged.
    first:Option<std::time::Instant>,queued:Option<std::time::Instant>
}
impl Probe{
    fn note(&mut self,outcome:&'static str){self.last=outcome;*self.counts.entry(outcome).or_default()+=1;}
}
/// Selection belongs to one scene load. A deselected job is cancelled through its
/// existing lease/token path. Once promoted, its staged pages keep their worker submitter.
#[derive(Clone)]
pub struct SceneUploadPriority(Arc<AtomicBool>);

impl SceneUploadPriority {
    pub fn new(selected: bool) -> Self { Self(Arc::new(AtomicBool::new(selected))) }
    pub fn select(&self) { self.0.store(true, Ordering::Release); }
    pub fn is_selected(&self) -> bool { self.0.load(Ordering::Acquire) }
}

#[derive(Clone)]
enum UploadPriority {
    Fixed(bool),
    Scene(SceneUploadPriority),
}

impl UploadPriority {
    fn foreground(&self) -> bool {
        match self {
            Self::Fixed(value) => *value,
            Self::Scene(priority) => priority.is_selected(),
        }
    }

    fn worker_may_flush(&self, clients: &AtomicUsize) -> bool {
        self.foreground() && clients.load(Ordering::Acquire) != 0
    }
}

struct WindowState{
    owner_epoch: UploadOwner,
    priority: UploadPriority,
    id:u64,store:Arc<Store>,clients:AtomicUsize,inner:Mutex<Inner>,
    /// Frame-thread polls that found the window locked by the upload thread.
    blocked:AtomicU64
}
/// An upload error ends the world, unless the world is closing, nobody waits for the window or its source was withdrawn.
fn record_upload_error(owner:&UploadOwner,clients:&AtomicUsize,source_live:bool,cause:impl FnOnce()->String){
    if !owner.closed()&&clients.load(Ordering::Acquire)!=0&&source_live{owner.fail(cause());}
}
impl Drop for WindowState{
    fn drop(&mut self){
        self.store.live_windows.fetch_sub(1,Ordering::AcqRel);
        if let Ok(inner)=self.inner.get_mut(){
            let source=inner.source.take();
            let work=inner.work.take();
            let assets=std::mem::take(&mut inner.assets);
            self.store.cleanup.lock().unwrap().push_back(Cleanup::Window(source,work,assets));
        }
    }
}
enum Cleanup{
    Passed(Arc<AtomicBool>),
    DrawHandles(Vec<(Key,Raw)>),
    FrameViews(Vec<wgpu::TextureView>,Arc<Store>),
    TrimIdle, Asset(Option<Raw>,Option<Charge>,u64),Window(Option<RendererPrepared>,Option<Work>,Vec<Arc<Asset>>)
}
struct Store{
    device:wgpu::Device,queue:wgpu::Queue,identity:QueueIdentity,limits:Limits,scope:UploadScope,health:Arc<dyn DeviceHealth>,ledger:Arc<Ledger>,cache:Mutex<BTreeMap<Key,Weak<Asset>>>,windows:Mutex<VecDeque<Arc<WindowState>>>,cleanup:Mutex<VecDeque<Cleanup>>,next:AtomicU64,live_windows:AtomicUsize,poll_error:Arc<Mutex<Option<String>>>,
    submissions: Arc<Mutex<()>>,
    /// Reused chunk-size COPY_SRC staging buffers, re-mapped for write on the
    /// background thread after their copy completed (no per-chunk creation).
    staging_pool:Arc<Mutex<Vec<wgpu::Buffer>>>,
    /// Destination allocations of retired assets, reused by identical shape so
    /// streaming does not create/destroy large resources per window.
    resource_pool:Mutex<Vec<(PoolKey,Raw)>>,
    /// 908: byte bound of `resource_pool` (oldest returned first out); raised by
    /// what the texture prewarm adds so a prewarmed set never evicts itself.
    pool_cap_bytes:AtomicU64,
    /// Windows older than this pressure sample relinquish resources when their final lease retires.
    discard_before: AtomicU64,
    // Late retirements from windows already on the low-budget device at close restart the idle timer.
    idle_rearm_before: AtomicU64,
    scratch:Mutex<Vec<u8>>,
    /// 900b: device allocations made by the store [buffers, textures, staging] (cumulative).
    /// 900c: a buffer allocation is an arena chunk or a dedicated (larger than a chunk) buffer.
    allocs:[AtomicU64;3],
    /// Stage() wall ns split
    /// [reserve, staging buffer, source read, map+copy+unmap, calls, rows, bytes, new staging buffers].
    stage_split:[AtomicU64;8],
    /// 900c: buffer arenas, one per usage set; buffer resources are sub-allocated ranges.
    arenas:Mutex<Vec<Arena>>,
    /// While set (the viewer sets it before the
    /// first presented frame), the upload thread keeps stepping its windows for up to
    /// EAGER_SLICE_MS per tick while a step makes progress, instead of one step per window and a
    /// 1 ms sleep. bin-48 measured one step per window per ~2.3 ms tick as the start-up limit
    /// (5-8 copies per window per priming frame, 0 budget refusals).
    eager:AtomicBool,
    loading:AtomicBool,
    /// loadperf build 11: helper upload threads alive (see [`Store::start_loading_helpers`]).
    helpers:AtomicUsize,
    /// loadperf build 11: one thread at a time looks a resource up in `cache`, creates it and enters it, so two
    /// windows stepped side by side never create the same resource twice.
    create_gate:Mutex<()>,
    /// An eager round steps up to 8 windows that
    /// still upload and passes over uploaded ones. Uploaded windows stay in `windows` while they
    /// are leased, so with 13 uploaded and 3 uploading windows an 8-job round often stepped none,
    /// ended the eager slice and slept: each upload advanced about one step per tick (pause-v8:
    /// 300-470 steps/s per window whether 1 or 4 uploaded, 0.23 ms CPU per step).
    pending_rounds:AtomicBool,
    /// idle: (start of the current idle stretch, trimmed in it) for [`UploadQueue::idle_tick`].
    idle:Mutex<(Option<std::time::Instant>,bool)>
}
/// The eager upload thread's time slice per tick.
const EAGER_SLICE_MS:u64=8;
const FOREGROUND_STEP_LIMIT: usize = 128;
const FOREGROUND_BATCH_BYTES: u64 = 4 << 20;
const FOREGROUND_BATCH_LATENCY: Duration = Duration::from_millis(4);
/// loadperf build 10: staged bytes at which the worker submits a batch of its own while the scene loads.
const LOADING_BATCH_BYTES: u64 = 16 << 20;
/// loadperf Report 87: eliminate head-of-line blocking on unready shared textures across
/// parallel seed windows, pack small loading copies into 1 MiB `OpenStaging` pages, batch up to
/// 32 resources per `step()` while `loading` is active, flush the final tail batch immediately
/// once all copies are queued, and default loading upload threads to 4. Off: `D2R_UPLOAD_NO_HOL=0`.
pub const UPLOAD_NO_HOL_ENV: &str = "D2R_UPLOAD_NO_HOL";
pub fn upload_no_hol_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var(UPLOAD_NO_HOL_ENV).map_or(true, |v| v.trim() != "0"))
}
/// loadperf build 11: upload threads while the scene loads its start windows (the store's own thread plus
/// helpers that end with the loading). Profile of build 9: one thread worked 0.7 s for the 1.77 GiB of the five
/// start windows (source reads, mesh plans, texture creation, copies into staging memory) and the first resident
/// frame waited for it. `D2R_UPLOAD_LOADING_THREADS=<n>` (default 4 with `UPLOAD_NO_HOL`, else 3; at most 6; 1: the store's thread alone).
fn loading_threads()->usize{
    static N:OnceLock<usize>=OnceLock::new();
    *N.get_or_init(||{
        let def=if upload_no_hol_on(){4usize}else{3usize};
        std::env::var("D2R_UPLOAD_LOADING_THREADS").ok().and_then(|v|v.trim().parse().ok()).unwrap_or(def).clamp(1,6)
    })
}
thread_local!{
    /// The staging scratch of a thread that found the store's scratch in use by another upload thread.
    static STAGE_SCRATCH:std::cell::RefCell<Vec<u8>>=const{std::cell::RefCell::new(Vec::new())};
}
/// loadperf build 14: see `Store::stage`.
fn stage_direct()->bool{
    static ON:OnceLock<bool>=OnceLock::new();
    *ON.get_or_init(||std::env::var("D2R_STAGE_DIRECT").map_or(true,|v|v.trim()!="0"))
}
/// loadperf build 14: copies of one resource a step stages while the scene loads its start windows (a step
/// staged one copy; about 30 us of a step are its checks and locks, as much as the copy of a small mip).
/// `D2R_UPLOAD_STEP_COPIES=<n>` (1 to 64); 1: one copy per step, as before.
fn step_copies()->usize{
    static N:OnceLock<usize>=OnceLock::new();
    *N.get_or_init(||std::env::var("D2R_UPLOAD_STEP_COPIES").ok().and_then(|v|v.trim().parse().ok()).unwrap_or(8usize).clamp(1,64))
}
/// Windows one upload-thread round steps.
const ROUND_STEPS:usize=8;
/// Queue entries one round may visit. With `pending_rounds` every queued window once;
/// otherwise the former ROUND_STEPS jobs.
fn round_visits(pending_rounds:bool,queued:usize)->usize{if pending_rounds{queued}else{ROUND_STEPS}}
/// Whether a visited job uses one of the round's ROUND_STEPS. With `pending_rounds`
/// only a job that stepped (an upload still in progress) does; otherwise every popped job.
fn counts_toward_round(ran:bool,pending_rounds:bool)->bool{ran||!pending_rounds}
/// Step outcomes that moved an upload forward (the others wait on the frame thread, a ledger or
/// another owner).
fn step_progressed(last:&str)->bool{matches!(last,"plan built"|"created"|"staged"|"shared ready"|"shared deferred"|"uploaded")}

/// A selected scene may advance several mip/mesh copies before its next round-robin visit.
/// A driver call cannot be preempted, so enforce the time limit between steps.
fn advance_upload_turn(foreground: bool, mut step: impl FnMut() -> (bool, bool)) -> (bool, bool) {
    if !foreground {
        return step();
    }
    let until = std::time::Instant::now() + Duration::from_millis(3);
    let mut progressed = false;
    for _ in 0..FOREGROUND_STEP_LIMIT {
        let (keep, advanced) = step();
        progressed |= advanced;
        if !keep || !advanced || std::time::Instant::now() >= until {
            return (keep, progressed);
        }
    }
    (true, progressed)
}

fn revoked(error: &src::Error) -> bool {
    use d2r_map::{authority::Error::Revoked, cache::Error::Graph, encoded::Error::Authority};
    matches!(error, src::Error::Owner(Graph(Authority(Revoked))) | src::Error::Authority(Revoked))
}

// An admitted upload may still be planning a window when shutdown revokes its
// demand. Treat this like revocation at the start of the step, but only when
// both the read and this window's token confirm cancellation during retirement.
fn cancelled_during_close(
    error: &rt::Error,
    closing: bool,
    check: impl FnOnce() -> src::Result<()>,
) -> bool {
    closing
        && matches!(error, rt::Error::Renderer(cause) if revoked(cause))
        && check().is_err_and(|cause| revoked(&cause))
}

#[cfg(test)]
mod upload_turn_tests {
    use super::{advance_upload_turn, SceneUploadPriority, UploadPriority, FOREGROUND_STEP_LIMIT};

    #[test]
    fn closing_upload_requires_revocation_of_the_same_window() {
        use super::{cancelled_during_close, rt, src};
        use d2r_map::{authority, cache, encoded};
        let graph = |reason| src::Error::Owner(cache::Error::Graph(encoded::Error::Authority(reason)));
        let demand = || graph(authority::Error::Revoked);
        let pin = || src::Error::Authority(authority::Error::Revoked);
        for cause in [demand(), pin()] {
            let error = rt::Error::Renderer(cause);
            assert!(cancelled_during_close(&error, true, || Err(demand())));
            assert!(cancelled_during_close(&error, true, || Err(pin())));
            assert!(!cancelled_during_close(&error, false, || Err(demand())));
            assert!(!cancelled_during_close(&error, true, || Ok(())));
            assert!(!cancelled_during_close(&error, true, || Err(graph(authority::Error::Stale))));
        }
        for error in [
            rt::Error::Worker("copy failed".into()),
            rt::Error::Poisoned,
            rt::Error::Renderer(src::Error::Invalid("layout")),
            rt::Error::Renderer(graph(authority::Error::ForeignEpoch)),
            rt::Error::Renderer(graph(authority::Error::Stale)),
        ] {
            assert!(!cancelled_during_close(&error, true, || Err(demand())));
        }
    }

    #[test]
    fn selecting_an_admitted_scene_promotes_only_its_window() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let selected = SceneUploadPriority::new(false);
        let queue_priority = UploadPriority::Scene(selected.clone());
        let admitted = queue_priority.clone();
        let other_window = UploadPriority::Scene(SceneUploadPriority::new(false));
        let gameplay = UploadPriority::Fixed(false);
        let clients = AtomicUsize::new(1);
        assert!(!admitted.worker_may_flush(&clients));

        // Input still reaches the admitted window after its queue handle goes away.
        drop(queue_priority);
        selected.select();
        selected.select();
        assert!(admitted.worker_may_flush(&clients));
        assert!(!other_window.worker_may_flush(&clients));
        assert!(!gameplay.worker_may_flush(&clients));

        // Dropping the last pending lease withdraws worker submission eligibility.
        // The state keeps its submission mode while already-submitted flights drain.
        clients.store(0, Ordering::Release);
        assert!(!admitted.worker_may_flush(&clients));
        assert!(admitted.foreground());
        assert!(!other_window.foreground());
        assert!(UploadPriority::Scene(SceneUploadPriority::new(true)).foreground());
    }

    #[test]
    fn gameplay_gets_one_step_and_selected_scene_yields_on_wait_drop_or_limit() {
        let mut steps = 0;
        assert_eq!(advance_upload_turn(false, || { steps += 1; (true, true) }), (true, true));
        assert_eq!(steps, 1);
        let mut steps = 0;
        assert_eq!(advance_upload_turn(true, || { steps += 1; (true, true) }), (true, true));
        assert!((1..=FOREGROUND_STEP_LIMIT).contains(&steps));
        for keep in [true, false] {
            let mut steps = 0;
            assert_eq!(advance_upload_turn(true, || { steps += 1; (keep, false) }), (keep, false));
            assert_eq!(steps, 1);
        }
    }
}
#[derive(Clone,Debug,PartialEq,Eq)]
enum PoolKey{Buffer(u64,wgpu::BufferUsages),Texture(wgpu::Extent3d,u32,wgpu::TextureFormat,wgpu::TextureDimension)}
/// 900c: holds the catalogue's distinct texture identities (323 on the 151 route) plus spares.
const RESOURCE_POOL_CAP:usize=1024;
/// idle (AUTHORED host value): seconds of continuous upload idle before the idle trim.
const IDLE_TRIM_S:f64=2.0;
fn idle_trim_after()->Duration{
    static S:std::sync::OnceLock<f64>=std::sync::OnceLock::new();
    Duration::from_secs_f64(*S.get_or_init(||std::env::var("D2R_IDLE_TRIM_S").ok().and_then(|v|v.parse::<f64>().ok()).filter(|v|v.is_finite()&&*v>=0.).unwrap_or(IDLE_TRIM_S)))
}
/// idle: `name`=0 turns that part of the idle trim off (both ON by default).
fn idle_trim_switch(name:&str)->bool{std::env::var(name).map_or(true,|v|v!="0")}
/// Arena prewarm copies at most this many windows. The prewarm
/// sizes `copies` windows of the first prepared window's per-class buffer bytes and keeps those chunks
/// for the whole run; the viewer passes its GPU window cap (30). Lane run (bank_template prim-2): arena
/// 1.40 GiB in 13 chunks with 1.08 GiB free while 19 windows were bound (0.32 GiB used); another run
/// prewarmed 0.39 GiB (the first window differs). Above the prewarm the arena adds chunks on demand
/// (upload thread) and frees wholly free ones (908 rule). `D2R_ARENA_PREWARM_COPIES=N` overrides
/// (0 = no cap: the copies the caller asks for).
pub const ARENA_PREWARM_COPIES_MAX:usize=8;
fn arena_prewarm_copies(requested:usize)->usize{
    static CAP:std::sync::OnceLock<usize>=std::sync::OnceLock::new();
    let cap=*CAP.get_or_init(||{
        let n=std::env::var("D2R_ARENA_PREWARM_COPIES").ok().and_then(|v|v.parse::<usize>().ok()).unwrap_or(ARENA_PREWARM_COPIES_MAX);
        println!("arenacap: arena prewarm at most {} window copies (AUTHORED host limit; D2R_ARENA_PREWARM_COPIES=0 = uncapped)",if n==0{"all requested".to_string()}else{n.to_string()});
        n
    });
    prewarm_copies(requested,cap)
}
pub(crate) fn prewarm_copies(requested:usize,cap:usize)->usize{if cap==0{requested}else{requested.min(cap)}}
/// 900c: arena chunk size when no prewarm sized the usage class.
const ARENA_CHUNK_DEFAULT:u64=64<<20;
/// 900c: largest arena chunk (and the cap for prewarm-sized chunks).
const ARENA_CHUNK_MAX:u64=256<<20;
fn pool_key(raw:&Raw)->PoolKey{match raw{Raw::Buffer(b)=>PoolKey::Buffer(b.buffer.size(),b.usage()),Raw::Texture(t)=>PoolKey::Texture(t.size(),t.mip_level_count(),t.format(),t.dimension())}}
/// 908: default byte bound of the retired-resource pool (`D2R_UPLOAD_POOL_MIB` overrides).
/// The entry cap alone let shapes that are never requested again (streamed windows
/// whose shapes differ from the prewarmed catalogue) hold device memory for the
/// process lifetime; past the device budget WDDM backs them with system memory.
/// A1 (memory Stage A, AUTHORED host limit): 1536 -> 256 MiB.
const RESOURCE_POOL_BYTES_DEFAULT:u64=256<<20;
fn pool_bytes_default()->u64{std::env::var("D2R_UPLOAD_POOL_MIB").ok().and_then(|v|v.parse::<u64>().ok()).map_or(RESOURCE_POOL_BYTES_DEFAULT,|m|m<<20)}
/// 908: device bytes of a pooled resource (buffer size; texture: every mip of every layer/slice).
fn raw_bytes(raw:&Raw)->u64{match raw{Raw::Buffer(b)=>b.buffer.size(),Raw::Texture(t)=>{
    let f=t.format();let (bw,bh)=f.block_dimensions();let bs=f.block_copy_size(None).unwrap_or(4) as u64;let e=t.size();
    (0..t.mip_level_count()).map(|m|{let w=(e.width>>m).max(1).div_ceil(bw) as u64;let h=(e.height>>m).max(1).div_ceil(bh) as u64;
        let d=if t.dimension()==wgpu::TextureDimension::D3{(e.depth_or_array_layers>>m).max(1)}else{e.depth_or_array_layers} as u64;w*h*d*bs}).sum()
}}}
/// 908: pool admission. Order = return order (oldest first). Entries leave oldest
/// first while the pool is above its byte or entry bound; `miss` (an allocation the
/// pool could not serve) also frees the oldest entry while the pool holds more than
/// its prewarmed bytes (`cap_bytes` minus the default bound), so shapes nobody asks for
/// drain out under streaming while matched shapes keep cycling to the back.
fn pool_trim(pool:&mut Vec<(PoolKey,Raw)>,cap_bytes:u64,miss:bool)->Vec<Raw>{
    let mut total:u64=pool.iter().map(|(_,r)|raw_bytes(r)).sum();
    let mut out=Vec::new();
    if miss&&!pool.is_empty()&&total>cap_bytes.saturating_sub(pool_bytes_default()){let (_,r)=pool.remove(0);total-=raw_bytes(&r);out.push(r);}
    while !pool.is_empty()&&(total>cap_bytes||pool.len()>RESOURCE_POOL_CAP){let (_,r)=pool.remove(0);total-=raw_bytes(&r);out.push(r);}
    out
}

/// The usage of a store buffer of `role` (the same flags the per-role dedicated buffers had).
fn role_usage(role:BufferRole)->wgpu::BufferUsages{
    let usage=match role{
        BufferRole::Vertex=>wgpu::BufferUsages::VERTEX|wgpu::BufferUsages::STORAGE,BufferRole::Index=>wgpu::BufferUsages::INDEX|wgpu::BufferUsages::STORAGE,BufferRole::ConstantBank|BufferRole::GrassConstants=>wgpu::BufferUsages::UNIFORM,_=>wgpu::BufferUsages::STORAGE
    };
    usage|wgpu::BufferUsages::COPY_DST|wgpu::BufferUsages::COPY_SRC
}
/// 900c: destination texture shape (width, height, depth/layers, mips, format, dimension).
#[derive(Clone,Copy,Debug,PartialEq,Eq,Hash)]
struct ShapeKey(u32,u32,u32,u32,wgpu::TextureFormat,wgpu::TextureDimension);
impl ShapeKey{
    fn of(d:&src::TextureDescriptor)->Self{
        let(f,_,_)=format(d.format);
        Self(d.width,d.height,d.layers,d.mips,f,if d.dimension==src::ResourceDimension::Texture3d{wgpu::TextureDimension::D3}else{wgpu::TextureDimension::D2})
    }
    /// Bytes of all mips (the source footprint; device padding not included).
    fn bytes(&self)->u64{
        let (block,_)=self.4.block_dimensions();
        let bytes=self.4.block_copy_size(None).unwrap_or(16) as u64;
        (0..self.3).map(|m|{
            let (w,h)=((self.0>>m).max(1),(self.1>>m).max(1));
            let d=if self.5==wgpu::TextureDimension::D3{(self.2>>m).max(1)}else{self.2};
            w.div_ceil(block) as u64*h.div_ceil(block) as u64*bytes*d as u64
        }).sum()
    }
}
/// The source descriptor of an original asset declaration's `shape` (the same
/// field/format mapping as `renderer_prep`; fields the pool key ignores are zero).
fn texture_desc_of(v:&serde_json::Value)->Result<src::TextureDescriptor>{
    let s=&v["shape"];
    let n=|k:&str|s[k].as_u64().and_then(|v|u32::try_from(v).ok()).ok_or_else(||bad(format!("asset shape field {k}")));
    use src::TextureFormat::*;
    let format=match n("format")?{2=>Rgba32Float,10=>Rgba16Float,28=>Rgba8Unorm,29=>Rgba8Srgb,77=>Bc3Unorm,78=>Bc3Srgb,80=>Bc4Unorm,95=>Bc6hUf16,41=>R32Float,_=>return Err(bad("unsupported asset texture format"))};
    let dimension=match s["resourceDimension"].as_str(){Some("texture2d")=>src::ResourceDimension::Texture2d,Some("texture3d")=>src::ResourceDimension::Texture3d,_=>return Err(bad("unsupported asset resource dimension"))};
    Ok(src::TextureDescriptor{kind:0,width:n("width")?,height:n("height")?,layers:n("layers")?,mips:n("mips")?,source_format:0,format,dimension,view:src::TextureView::Texture2d,sample_count:1,sample_quality:0,resource_flags:0,most_detailed_mip:0,first_array_slice:0,array_size:None,plane_slice:0,min_lod_clamp_bits:0})
}
/// 900c: the upload thread runs above normal priority. It holds wgpu device locks
/// (poll/maintain, submit) that the frame and finisher threads (THREAD_PRIORITY_HIGHEST)
/// wait for; at normal priority it can be preempted by the CPU-bound preparation
/// workers while holding them (hypothesis for the 900-vk-r12 finish stalls with
/// finisher wall >> finisher CPU and no allocations, frames 796/1561). Its own work is short.
#[cfg(windows)]
fn upload_thread_priority(){
    #[link(name="kernel32")]
    unsafe extern "system"{
        fn SetThreadPriority(h:*mut std::ffi::c_void,priority:i32)->i32;
        fn GetCurrentThread()->*mut std::ffi::c_void;
    }
    // THREAD_PRIORITY_ABOVE_NORMAL
    unsafe{SetThreadPriority(GetCurrentThread(),1)};
}
#[cfg(not(windows))]
fn upload_thread_priority(){}
/// 900c: chunk staging buffers kept (and prewarmed): the ledger admits staging_bytes/2 in
/// flight; the same number again covers buffers still re-mapping after their copy
/// (900c-vk-r13 allocated 5 at a re-upload with the in-flight cap).
/// A new staging buffer is sized to its copy in power-of-two
/// classes (at least STAGING_CLASS_MIN) instead of at least one 4 MiB chunk. Run 87turnB
/// measured stage() wall time 13.3 s in a 480-frame turn, 12.1 s of it getting a staging buffer:
/// 9805 of 21626 stages created a new >= 4 MiB mapped-at-creation buffer (about 1.2 ms each)
/// for copies of 126 KB on average, and the 64 MiB idle pool held only 16 of them.
/// D2R_STAGING_CLASS=0 = the former chunk-sized buffers.
pub const STAGING_CLASS_MIN:u64=16<<10;
fn staging_class_on()->bool{
    static ON:OnceLock<bool>=OnceLock::new();
    *ON.get_or_init(||{
        let on=std::env::var("D2R_STAGING_CLASS").map_or(true,|v|v.trim()!="0");
        println!("906 stagesize staging buffers {} (AUTHORED: copy-sized power-of-two classes, at least {} KiB, best-fit pool reuse; D2R_STAGING_CLASS=0 = at least one chunk each)",if on{"ON"}else{"OFF"},STAGING_CLASS_MIN>>10);
        on
    })
}
fn staging_buffer_size(need:u64,chunk:u64,class:bool)->u64{
    if class{need.max(STAGING_CLASS_MIN).next_power_of_two()}else{need.max(chunk)}
}
fn staging_ring_cap(l:&Limits)->usize{(staging_pool_bytes(l)/l.chunk_bytes).max(1) as usize}
/// arrow stagecap (root 23:42 from bank's memory census, AUTHORED host bound): idle mapped staging
/// buffers kept for reuse ("original-map-staging" pool; 252 MiB pooled at the old 256 MiB ring cap).
/// Default 64 MiB; `D2R_STAGING_POOL_MIB` overrides (256 = the old pool). Never above `staging_bytes`.
/// In-flight staging is not bounded by this (the staging charge does that); only the idle pool is.
pub const STAGING_POOL_BYTES_DEFAULT:u64=64<<20;
fn staging_pool_bytes(l:&Limits)->u64{
    staging_pool_bound(l,std::env::var("D2R_STAGING_POOL_MIB").ok().and_then(|v|v.trim().parse::<u64>().ok()))
}
fn staging_pool_bound(l:&Limits,mib:Option<u64>)->u64{mib.map_or(STAGING_POOL_BYTES_DEFAULT,|m|m<<20).min(l.staging_bytes).max(l.chunk_bytes)}
/// arrow stagecap: a returned staging buffer stays idle in the pool only while the pool holds at most `cap` bytes.
fn staging_fits(pool:&[wgpu::Buffer],size:u64,cap:u64)->bool{pool.iter().map(|b|b.size()).sum::<u64>()+size<=cap}
static NEXT_QUEUE_DOMAIN:AtomicU64=AtomicU64::new(1);
static STORES:OnceLock<Mutex<Vec<Weak<Store>>>>=OnceLock::new();
impl Store{
    fn restart_idle_timer(&self) {
        if let Ok(mut idle) = self.idle.lock() {
            *idle = (None, false);
        }
    }
    // Even refusal must not make a large source bundle's final Drop occur in
    // Bevy Update. Poisoned custody deliberately leaks instead of releasing it.
    fn defer_source(&self,source:RendererPrepared){match self.cleanup.lock(){Ok(mut q)=>q.push_back(Cleanup::Window(Some(source),None,Vec::new())),Err(_)=>std::mem::forget(source)}}
    fn shared(device:wgpu::Device,queue:wgpu::Queue,generation:u64,health:Arc<dyn DeviceHealth>,limits:Limits,scope:UploadScope)->Result<Arc<Self>>{
        limits.check()?;
        health.check()?;
        let mut registry=STORES.get_or_init(||Mutex::new(Vec::new())).lock().map_err(|_|bad("device registry poisoned"))?;
        registry.retain(|w|w.strong_count()>0);
        for weak in registry.iter(){
            if let Some(s)=weak.upgrade(){
                if s.device==device{
                    if s.queue!=queue||s.identity.device_generation!=generation||s.limits!=limits||s.scope!=scope||!Arc::ptr_eq(&s.health,&health){
                        return Err(bad("same actual device must use one queue/generation/health/budget domain"));
                    }
                    return Ok(s);
                }
            }
        }
        let id=QueueIdentity{
            device_generation:generation,queue:NEXT_QUEUE_DOMAIN.fetch_add(1,Ordering::AcqRel)
        }
        ;
        let s=Arc::new(Self{
            device,queue,identity:id,limits,scope,health,ledger:Arc::new(Ledger{
                limits,state:Mutex::new(Accounting::default())
            }
            ),cache:Mutex::new(BTreeMap::new()),windows:Mutex::new(VecDeque::new()),cleanup:Mutex::new(VecDeque::new()),next:AtomicU64::new(1),live_windows:AtomicUsize::new(0),poll_error:Arc::default(),staging_pool:Arc::new(Mutex::new(Vec::new())),resource_pool:Mutex::new(Vec::new()),pool_cap_bytes:AtomicU64::new(pool_bytes_default()),discard_before:AtomicU64::new(0),idle_rearm_before:AtomicU64::new(0),scratch:Mutex::new(Vec::new()),allocs:Default::default(),stage_split:Default::default(),arenas:Mutex::new(Vec::new()),eager:AtomicBool::new(false),loading:AtomicBool::new(false),helpers:AtomicUsize::new(0),create_gate:Mutex::new(()),pending_rounds:AtomicBool::new(false),idle:Mutex::new((None,false)),
            submissions: Arc::new(Mutex::new(())),
        }
        );
        registry.push(Arc::downgrade(&s));
        let weak=Arc::downgrade(&s);
        thread::Builder::new().name("d2r-map-upload".into()).spawn(move||{
            upload_thread_priority();
            while let Some(s)=weak.upgrade(){
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(||s.tick())).is_err() {
                    s.poll_error.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(||"device upload worker panicked".into());
                    return;
                }
                drop(s);
                thread::sleep(Duration::from_millis(1));
            }
        }
        ).map_err(|e|bad(e.to_string()))?;
        Ok(s)
    }
    fn create(self:&Arc<Self>,p:&ResourcePlan,owner:u64,epoch:&UploadOwner)->Result<Option<Arc<Asset>>>{
        self.healthy()?;
        let Some(charge)=self.ledger.try_reserve(p.bytes,false)? else{
            return Ok(None);
        }
        ;
        let device_limits=self.device.limits();
        if p.bytes>device_limits.max_buffer_size&&matches!(&p.data,Data::Buffer{
            ..
        }
        ){
            return Err(bad("source buffer exceeds actual device limit"));
        }
        let mut keep=None;
        let raw=match &p.data{
            Data::Buffer{
                role,..
            }
            =>{
                Raw::Buffer(self.arena_range(role_usage(*role),p.bytes)?)
            }
            ,Data::Resident{
                descriptor:d,id
            }
            =>{
                #[cfg(feature="map-display")]
                let(t,ring)=crate::terrain_cache_compute::bind_resident_texture(id).ok_or_else(||bad("b3ring: resident ring texture not registered (released before bind)"))?;
                #[cfg(not(feature="map-display"))]
                let(t,ring):(wgpu::Texture,Arc<ResidentKeep>)={let _=id;return Err(bad("b3ring: resident ring slot needs the map-display885 terrain compute"))};
                let(f,_,_)=format(d.format);
                if t.width()!=d.width||t.height()!=d.height||t.mip_level_count()!=d.mips||t.format()!=f||d.layers!=1{
                    return Err(bad("b3ring: resident ring texture shape differs from its declaration"));
                }
                keep=Some(ring);
                Raw::Texture(t)
            }
            ,Data::Texture{
                descriptor:d,..
            }
            =>{
                if d.dimension==src::ResourceDimension::Texture3d{
                    if d.width>device_limits.max_texture_dimension_3d||d.height>device_limits.max_texture_dimension_3d||d.layers>device_limits.max_texture_dimension_3d{
                        return Err(bad("original 3D texture exceeds device limits"));
                    }
                }
                else if d.width>device_limits.max_texture_dimension_2d||d.height>device_limits.max_texture_dimension_2d||d.layers>device_limits.max_texture_array_layers{
                    return Err(bad("original texture exceeds device limits"));
                }
                let(f,block,_)=format(d.format);
                if block==4&&!self.device.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC){
                    return Err(bad("original BC feature absent"));
                }
                if block==4&&d.dimension==src::ResourceDimension::Texture3d&&!self.device.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC_SLICED_3D){
                    return Err(bad("original BC3D feature absent"));
                }
                let size=wgpu::Extent3d{width:d.width,height:d.height,depth_or_array_layers:d.layers};
                let dim=if d.dimension==src::ResourceDimension::Texture3d{wgpu::TextureDimension::D3}else{wgpu::TextureDimension::D2};
                if let Some(r)=self.pooled(&PoolKey::Texture(size,d.mips,f,dim)){r}else{
                self.allocs[1].fetch_add(1,Ordering::Relaxed);self.pool_miss();
                Raw::Texture(self.device.create_texture(&wgpu::TextureDescriptor{
                    label:Some("original-map"),size:wgpu::Extent3d{
                        width:d.width,height:d.height,depth_or_array_layers:d.layers
                    }
                    ,mip_level_count:d.mips,sample_count:d.sample_count,dimension:if d.dimension==src::ResourceDimension::Texture3d{
                        wgpu::TextureDimension::D3
                    }
                    else{
                        wgpu::TextureDimension::D2
                    }
                    ,format:f,usage:wgpu::TextureUsages::TEXTURE_BINDING|wgpu::TextureUsages::COPY_DST|wgpu::TextureUsages::COPY_SRC,texture_binding_view_dimension: None, view_formats:&[]
                }
                ))}
            }
        }
        ;
        self.healthy()?;
        Ok(Some(Arc::new(Asset{
            owner_epoch: epoch.clone(), key:p.key.clone(),
            raw:Mutex::new(Some(raw)),charge:Mutex::new(Some(charge)),store:self.clone(),owner,ready:AtomicBool::new(false),cancelled:AtomicBool::new(false),outstanding:AtomicUsize::new(0),queued_all:AtomicBool::new(false),resident:keep
        }
        )))
    }
    fn mapped_allocation(&self, bytes: u64, charge: Charge, exact_page: bool) -> Result<Arc<StagingAllocation>> {
        let mut pool = self.staging_pool.lock().map_err(|_|bad("staging pool poisoned"))?;
        let index = pool.iter().enumerate().filter(|(_, b)| b.size() >= bytes && (!exact_page || b.size() == bytes))
            .min_by_key(|(_, b)|b.size()).map(|(i,_)|i);
        let pooled = index.map(|i|pool.swap_remove(i));
        drop(pool);
        let buffer = pooled.unwrap_or_else(|| {
            self.allocs[2].fetch_add(1,Ordering::Relaxed);
            self.stage_split[7].fetch_add(1,Ordering::Relaxed);
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label:Some("original-map-staging"),
                size:if exact_page { bytes } else { staging_buffer_size(bytes,self.limits.chunk_bytes,staging_class_on()) },
                usage:wgpu::BufferUsages::COPY_SRC|wgpu::BufferUsages::MAP_WRITE,
                mapped_at_creation:true,
            })
        });
        Ok(Arc::new(StagingAllocation { buffer, _charge:charge, mapped:AtomicBool::new(true),
            pool:Arc::downgrade(&self.staging_pool), pool_bytes:staging_pool_bytes(&self.limits) }))
    }

    fn stage(self:&Arc<Self>,asset:Arc<Asset>,copy:&CopyPlan,foreground:bool,open:&mut Option<OpenStaging>)->Result<Option<Stage>>{
        let t0=std::time::Instant::now();
        let ss=&self.stage_split;
        let lap=|i:usize,t:&mut std::time::Instant|{let n=std::time::Instant::now();ss[i].fetch_add((n-*t).as_nanos() as u64,Ordering::Relaxed);*t=n;};
        let mut t=t0;
        self.healthy()?;
        // An open page is budgeted at its full capacity, even if its last range is small.
        // Whole mips and large mesh chunks can continue to use the normal pooled transport.
        let capacity = self.limits.chunk_bytes.min(1 << 20) / 256 * 256;
        let mut shared = None;
        if foreground && copy.staging_bytes <= capacity / 4 {
            if open.as_ref().is_some_and(|p| p.next + copy.staging_bytes > p.capacity) { open.take(); }
            if open.is_none() {
                if let Some(charge) = self.ledger.try_reserve(2 * capacity,true)? {
                    let allocation = self.mapped_allocation(capacity,charge,true)?;
                    *open=Some(OpenStaging{allocation,next:0,capacity});
                }
            }
            if let Some(page) = open {
                let at = page.next;
                // D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT: from any other offset, wgpu may first copy the
                // texels to a buffer of their own.
                page.next = align(at + copy.staging_bytes, 512)?;
                shared = Some((page.allocation.clone(), at));
            }
        }
        let in_page = shared.is_some();
        let (allocation, source_offset) = match shared {
            Some(region) => region,
            None => {
                let Some(charge)=self.ledger.try_reserve(2*copy.staging_bytes,true)? else {return Ok(None);};
                (self.mapped_allocation(copy.staging_bytes,charge,false)?,0)
            }
        };
        lap(0,&mut t);
        {
            // Reused scratch (no per-chunk allocation); mapped memory is write-only.
            lap(1,&mut t);
            let mut fill=|scratch:&mut Vec<u8>|->Result<()>{
                scratch.resize(copy.staging_bytes as usize,0);
                let payload:&mut [u8]=scratch;
                if copy.rows == 1 || copy.pitch == copy.row_bytes {
                    copy.view.read_exact_at(copy.source_offset, &mut payload[..copy.source_bytes as usize])?;
                } else {
                    for row in 0..copy.rows {
                        let start = row as usize * copy.pitch as usize;
                        copy.view.read_exact_at(
                            copy.source_offset + u64::from(row) * u64::from(copy.row_bytes),
                            &mut payload[start..start + copy.row_bytes as usize],
                        )?;
                    }
                }
                // A reused staging buffer keeps old bytes: zero the buffer-copy tail
                // beyond the source span (texture row padding is never copied).
                if copy.rows==1{payload[copy.source_bytes as usize..].fill(0);}
                lap(2,&mut t);
                let mut mapped=allocation.buffer.slice(source_offset..source_offset+copy.staging_bytes).get_mapped_range_mut().map_err(|e|bad(format!("staging mapping: {e}")))?;
                mapped.copy_from_slice(payload);
                Ok(())
            };
            // loadperf build 14: the source slices are written straight into the mapped range (one pass over the
            // bytes; the scratch route zero-fills, reads into the scratch and copies it). The bytes written are the
            // same: the source span, and zeros after it for a buffer copy. D2R_STAGE_DIRECT=0: the scratch route.
            if stage_direct(){
                let mut mapped=allocation.buffer.slice(source_offset..source_offset+copy.staging_bytes).get_mapped_range_mut().map_err(|e|bad(format!("staging mapping: {e}")))?;
                let mut put=|from:u64,len:u64,to:usize|->Result<()>{
                    let mut at=to;
                    copy.view.slices_at(from,len,|c|{mapped.slice(at..at+c.len()).copy_from_slice(c);at+=c.len();})?;
                    Ok(())
                };
                if copy.rows == 1 || copy.pitch == copy.row_bytes {
                    put(copy.source_offset,copy.source_bytes,0)?;
                } else {
                    for row in 0..copy.rows {
                        put(copy.source_offset + u64::from(row) * u64::from(copy.row_bytes),u64::from(copy.row_bytes),row as usize * copy.pitch as usize)?;
                    }
                }
                if copy.rows==1&&copy.staging_bytes>copy.source_bytes{
                    mapped.slice(copy.source_bytes as usize..copy.staging_bytes as usize).fill(0);
                }
                lap(2,&mut t);
            } else {
            // loadperf build 11: a second upload thread stages through its own scratch.
            match self.scratch.try_lock(){
                Ok(mut scratch)=>fill(&mut scratch)?,
                Err(std::sync::TryLockError::Poisoned(_))=>return Err(bad("staging scratch poisoned")),
                Err(std::sync::TryLockError::WouldBlock)=>STAGE_SCRATCH.with(|s|fill(&mut s.borrow_mut()))?,
            }
            }
        }
        if !in_page {allocation.seal();}
        lap(3,&mut t);
        ss[4].fetch_add(1,Ordering::Relaxed);ss[5].fetch_add(copy.rows as u64,Ordering::Relaxed);ss[6].fetch_add(copy.staging_bytes,Ordering::Relaxed);
        asset.outstanding.fetch_add(1,Ordering::AcqRel);
        Ok(Some(Stage{
            allocation,source_offset,asset,copy:copy.clone()
        }
        ))
    }
    /// 900c: `bytes` of an arena of `usage` (a new chunk only when no chunk has room);
    /// a request larger than the arena's chunk gets a dedicated buffer (exact-size pool).
    fn arena_range(&self,usage:wgpu::BufferUsages,bytes:u64)->Result<BufferRange>{
        let need=align(bytes,ARENA_ALIGN)?;
        let mut arenas=self.arenas.lock().map_err(|_|bad("buffer arena poisoned"))?;
        let i=match arenas.iter().position(|a|a.usage==usage){Some(i)=>i,None=>{arenas.push(Arena{usage,chunk_bytes:self.chunk_cap(ARENA_CHUNK_DEFAULT),chunks:Vec::new(),keep:0});arenas.len()-1}};
        let a=&mut arenas[i];
        if need<=a.chunk_bytes{
            let (buffer,offset)=match a.alloc(need){
                Some(r)=>r,
                None=>{
                    self.allocs[0].fetch_add(1,Ordering::Relaxed);
                    a.chunks.push(ArenaChunk::new(&self.device,usage,a.chunk_bytes));
                    a.alloc(need).ok_or_else(||bad("arena chunk smaller than its class"))?
                }
            };
            return Ok(BufferRange{buffer,offset,size:bytes,arena:true});
        }
        drop(arenas);
        let buffer=match self.pooled(&PoolKey::Buffer(bytes,usage)){Some(Raw::Buffer(r))=>r.buffer,_=>{self.allocs[0].fetch_add(1,Ordering::Relaxed);self.pool_miss();self.device.create_buffer(&wgpu::BufferDescriptor{
            label:Some("original-map"),size:bytes,usage,mapped_at_creation:false
        })}};
        Ok(BufferRange{buffer,offset:0,size:bytes,arena:false})
    }
    fn free_range(&self,r:&BufferRange,reclaim:bool)->u64 {
        let Ok(bytes)=align(r.size,ARENA_ALIGN) else{return 0};
        if let Ok(mut arenas)=self.arenas.lock() && let Some(a)=arenas.iter_mut().find(|a|a.usage==r.buffer.usage()) {
            return a.free(&r.buffer,r.offset,bytes,reclaim);
        }
        0
    }
    /// Chunk bytes limited by the device's max buffer size and ARENA_CHUNK_MAX (1 MiB multiple).
    fn chunk_cap(&self,bytes:u64)->u64{
        let max=self.device.limits().max_buffer_size.min(ARENA_CHUNK_MAX)/(1<<20)*(1<<20);
        bytes.div_ceil(1<<20).saturating_mul(1<<20).clamp(1<<20,max.max(1<<20))
    }
    fn pooled(&self,key:&PoolKey)->Option<Raw>{let mut pool=self.resource_pool.lock().ok()?;let i=pool.iter().position(|(k,_)|k==key)?;Some(pool.remove(i).1)}
    /// 908: return a retired allocation to the bounded pool (trimmed ones drop outside the lock).
    fn pool_return(&self,raw:Raw){let freed=match self.resource_pool.lock(){Ok(mut pool)=>{pool.push((pool_key(&raw),raw));pool_trim(&mut pool,self.pool_cap_bytes.load(Ordering::Relaxed),false)}Err(_)=>Vec::new()};drop(freed);}
    /// 908: an allocation the pool could not serve frees the oldest pooled entry.
    fn pool_miss(&self){let freed=match self.resource_pool.lock(){Ok(mut pool)=>pool_trim(&mut pool,self.pool_cap_bytes.load(Ordering::Relaxed),true),Err(_)=>Vec::new()};drop(freed);}
    fn healthy(&self)->Result<()>{
        self.health.check()?;
        if let Some(e)=&*self.poll_error.lock().map_err(|_|bad("poll status poisoned"))?{
            return Err(bad(e.clone()));
        }
        Ok(())
    }
    fn tick(self:&Arc<Self>){
        if let Err(e)=self.device.poll(wgpu::PollType::Poll){
            self.poll_error.lock().unwrap().get_or_insert_with(||format!("actual nonblocking device poll: {e}"));
        }
        self.cache.lock().unwrap().retain(|_,w|w.strong_count()>0);
        // Eager rounds while the store is eager and a round made progress.
        let slice_end=std::time::Instant::now()+Duration::from_millis(EAGER_SLICE_MS);
        loop{
        let mut progressed=false;
        // With `pending_rounds` a round visits each queued window at most once and
        // stops after 8 windows that stepped; otherwise the former 8 jobs per round.
        let pending_rounds=self.pending_rounds.load(Ordering::Acquire);
        let visits=round_visits(pending_rounds,self.windows.lock().unwrap().len());
        let mut stepped=0;
        for _ in 0..visits{
            if stepped==ROUND_STEPS{
                break;
            }
            let Some((advanced,ran))=self.visit() else{
                break
            }
            ;
            progressed |= advanced;
            if counts_toward_round(ran,pending_rounds){
                stepped+=1;
            }
        }
        if !progressed||!self.eager.load(Ordering::Acquire)||std::time::Instant::now()>=slice_end{
            break;
        }
        if let Err(e)=self.device.poll(wgpu::PollType::Poll){
            self.poll_error.lock().unwrap().get_or_insert_with(||format!("actual nonblocking device poll: {e}"));
        }
        }
        let mut retired_bytes = 0u64;
        let mut rearm_idle = false;
        loop{
            let drop_item=self.cleanup.lock().unwrap().pop_front();
            if drop_item.is_none(){
                break;
            }
            match drop_item.unwrap(){
                Cleanup::DrawHandles(handles)=>drop(handles),
                Cleanup::Passed(flag)=>flag.store(true,Ordering::Release),
                Cleanup::FrameViews(views,keep)=>{drop(views);drop(keep);},
                Cleanup::TrimIdle => {
                    let queue = UploadQueue { owner_epoch: UploadOwner::default(), store: self.clone(), priority: UploadPriority::Fixed(false) };
                    let receipt = queue.trim_idle(true, true);
                    if std::env::var("D2R_STAGE_WARM_TRACE").as_deref() == Ok("1") {
                        println!("906 StageWarm trimmed {receipt}");
                    }
                }
                Cleanup::Asset(raw,charge,owner)=>{
                    let reclaim = owner < self.discard_before.load(Ordering::Acquire);
                    // The last lease/fence can release well after the initial close and trim.
                    if !reclaim && raw.is_some() && owner < self.idle_rearm_before.load(Ordering::Acquire) {
                        rearm_idle = true;
                    }
                    // 900c: an arena range returns to its chunk (the arena buffer stays allocated).
                    let raw=match raw{Some(Raw::Buffer(r)) if r.arena=>{retired_bytes += self.free_range(&r,reclaim);None}raw=>raw};
                    if let Some(raw)=raw {
                        if reclaim { retired_bytes += raw_bytes(&raw); } else { self.pool_return(raw); }
                    }
                    drop(charge);
                }
                ,Cleanup::Window(source,work,assets)=>{
                    drop(work);
                    drop(assets);
                    drop(source);
                }
            }
        }
        if rearm_idle {
            self.restart_idle_timer();
        }
        if retired_bytes != 0 && self.discard_before.load(Ordering::Relaxed) != 0
            && std::env::var("D2R_STAGE_WARM_TRACE").as_deref() == Ok("1") {
            println!("906 StageWarm retired device_bytes={retired_bytes}");
        }
    }
    /// The next queued window: stepped, its staged copies submitted where the worker may, and queued again.
    /// `None`: no window is queued. `Some((advanced, ran))`: the upload moved forward / a step ran.
    /// loadperf build 11: the body of a `tick` round, shared with the loading helper threads. A window is in
    /// the queue once, so each thread steps a different one.
    fn visit(self:&Arc<Self>)->Option<(bool,bool)>{
        let job=self.windows.lock().unwrap().pop_front()?;
        let steps_before=job.inner.lock().map(|i|i.probe.steps).unwrap_or(0);
        // loadperf build 10: while the scene primes its start windows the worker seals and submits its own
        // batches, as it does for a foreground window (see `set_loading`).
        let loading = self.loading.load(Ordering::Acquire);
        let (keep, advanced) = advance_upload_turn(job.priority.foreground() || loading, || self.step_owned(&job));
        let ran=job.inner.lock().map(|i|i.probe.steps>steps_before).unwrap_or(false);
        let flush_loading = loading && job.clients.load(Ordering::Acquire) != 0;
        if keep && (job.priority.worker_may_flush(&job.clients) || flush_loading) {
            let queue = UploadQueue { owner_epoch: job.owner_epoch.clone(), priority: UploadPriority::Fixed(true), store: self.clone() };
            queue.flush_foreground(&job, advanced, flush_loading && !job.priority.foreground());
        }
        if keep{
            self.windows.lock().unwrap().push_back(job);
        }
        Some((advanced,ran))
    }
    /// loadperf build 11: starts the helper upload threads of a loading phase unless they run. Each steps queued
    /// windows like the store's thread and ends when the loading flag is cleared.
    fn start_loading_helpers(self:&Arc<Self>){
        let helpers=loading_threads()-1;
        if helpers==0||self.helpers.compare_exchange(0,helpers,Ordering::AcqRel,Ordering::Acquire).is_err(){
            return;
        }
        for _ in 0..helpers{
            let weak=Arc::downgrade(self);
            let spawned=thread::Builder::new().name("d2r-map-upload".into()).spawn(move||{
                upload_thread_priority();
                loop{
                    let Some(s)=weak.upgrade() else{
                        return
                    };
                    if !s.loading.load(Ordering::Acquire){
                        s.helpers.fetch_sub(1,Ordering::AcqRel);
                        return;
                    }
                    let round=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
                        let mut progressed=false;
                        let queued=s.windows.lock().unwrap().len();
                        for _ in 0..queued.min(ROUND_STEPS){
                            match s.visit(){
                                Some((advanced,_))=>progressed|=advanced,None=>break
                            }
                        }
                        progressed
                    }));
                    let Ok(progressed)=round else{
                        s.poll_error.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(||"device upload helper panicked".into());
                        s.helpers.fetch_sub(1,Ordering::AcqRel);
                        return;
                    };
                    drop(s);
                    if !progressed{
                        thread::sleep(Duration::from_millis(1));
                    }
                }
            });
            if spawned.is_err(){
                self.helpers.fetch_sub(1,Ordering::AcqRel);
            }
        }
    }
    /// Step one job and report whether the upload advanced. Never spin on readiness.
    fn step_owned(self: &Arc<Self>, job: &Arc<WindowState>) -> (bool, bool) {
        // Progress = this step ran and its note moved the upload forward. An
        // uploaded (or failed) job is not stepped but keeps its last note, so `last` alone kept
        // the eager loop spinning in full slices while it waited for the frame thread (run
        // 82turnB: 0.8M steps in 3.5 s on one window, frame interval p50 37.6 ms vs 27.6 fixed).
        let steps_before=job.inner.lock().map(|i|i.probe.steps).unwrap_or(0);
        let t_step=std::time::Instant::now();
        let keep=match std::panic::catch_unwind(std::panic::AssertUnwindSafe(||self.step(job))){
            Ok(keep)=>keep,Err(_)=>{
                job.owner_epoch.fail(format!("background upload window {} panicked", job.id));
                self.poll_error.lock().unwrap().get_or_insert_with(||"background upload panic; owners quarantined".into());
                true
            }
        }
        ;
        let step_ns=t_step.elapsed().as_nanos() as u64;
        let advanced=job.inner.lock().map(|mut i|{
            let ran=i.probe.steps>steps_before;
            if ran{i.probe.step_ns+=step_ns;i.probe.step_max_ns=i.probe.step_max_ns.max(step_ns);}
            ran&&step_progressed(i.probe.last)
        }).unwrap_or(false);
        (keep, advanced)
    }
    fn step(self:&Arc<Self>,job:&Arc<WindowState>)->bool{
        let admitted = job.owner_epoch.enter();
        let mut i=job.inner.lock().unwrap();
        let mut n=0;
        while n<i.flights.len(){
            if i.flights[n].phase.drained(){
                let flight=i.flights.swap_remove(n);
                i.probe.flights_drained+=1;
                for stage in flight.stages{
                    stage.asset.outstanding.fetch_sub(1,Ordering::AcqRel);
                    if stage.asset.queued_all.load(Ordering::Acquire)&&stage.asset.outstanding.load(Ordering::Acquire)==0&&!stage.asset.cancelled.load(Ordering::Acquire){
                        stage.asset.ready.store(true,Ordering::Release);
                    }
                    drop(stage);
                }
            }
            else{
                n+=1;
            }
        }
        let source_error=i.token.check().err().map(|e|e.to_string());
        let health_error=self.healthy().err().map(|e|e.to_string());
        if admitted.is_err()||i.error.is_some()||source_error.is_some()||job.clients.load(Ordering::Acquire)==0||health_error.is_some(){
            if i.error.is_none(){
                i.error=Some(source_error.or(health_error).unwrap_or_else(||"upload owner abandoned".into()));
            }
            for a in &i.assets{
                if a.owner==job.id&&!a.ready.load(Ordering::Acquire){
                    a.cancelled.store(true,Ordering::Release);
                }
            }
            i.open_staging.take();
            while let Some(stage)=i.stages.pop_front(){
                stage.asset.outstanding.fetch_sub(1,Ordering::AcqRel);
                drop(stage);
            }
            i.work=None;
        }
        if i.error.is_none()&&!i.uploaded{
            i.probe.steps+=1;
            i.probe.last_step=Some(std::time::Instant::now());
            if i.probe.first.is_none(){i.probe.first=i.probe.last_step;}
            let result=(||->Result<()>{
                if i.work.is_none(){
                    let plan=UploadPlan::build_scoped(i.source.as_ref().ok_or_else(||bad("upload source released before planning"))?.clone(),self.limits,self.scope)?;
                    if self.loading.load(Ordering::Relaxed){ // loadperf census only: bytes by mip level, for the mip tail question
                        let(mut mips,mut buffers,mut resident,mut textures,mut big)=([0u64;4],0u64,0usize,0usize,[0usize;3]);
                        for r in &plan.resources{
                            match &r.data{
                                Data::Buffer{..}=>buffers+=r.bytes,
                                Data::Resident{..}=>resident+=1,
                                Data::Texture{descriptor:d,..}=>{
                                    textures+=1;
                                    let m=d.width.max(d.height);
                                    big[0]+=(m>=2048) as usize;big[1]+=(m==1024) as usize;big[2]+=(m==512) as usize;
                                    for c in &r.copies{if let Destination::Texture{mip,..}=c.destination{mips[(mip as usize).min(3)]+=c.source_bytes;}}
                                }
                            }
                        }
                        let mib=|b:u64|b as f64/(1u64<<20) as f64;
                        println!("906 primeline t {:.0} plan census window id {}: {} textures ({} of 2048 or more, {} of 1024, {} of 512), MiB in mip 0 {:.1}, mip 1 {:.1}, mip 2 {:.1}, mips 3 and up {:.1}; buffers {:.1} MiB; {} resident ring textures",crate::world_limits::t_ms(),job.id,textures,big[0],big[1],big[2],mib(mips[0]),mib(mips[1]),mib(mips[2]),mib(mips[3]),mib(buffers),resident);
                    }
                    i.work=Some(Work{
                        plan,resource:0,copy:0,current:None,active_resource:0,shared_pending:Vec::new(),retry:VecDeque::new()
                    }
                    );
                    i.probe.note("plan built");
                    return Ok(());
                }
                let mut work=i.work.take().unwrap();
                let no_hol=upload_no_hol_on();
                let loading_on=self.loading.load(Ordering::Relaxed);
                let max_res=if no_hol&&loading_on{32usize}else{1usize};
                let mut did_res=0usize;
                loop{
                    if work.current.is_none()&&work.retry.is_empty()&&work.resource==work.plan.resources.len(){
                        if !work.shared_pending.is_empty(){
                            let mut still=Vec::new();
                            for (ri,a) in std::mem::take(&mut work.shared_pending){
                                if a.ready.load(Ordering::Acquire){
                                    continue;
                                }
                                if a.cancelled.load(Ordering::Acquire)||a.owner_epoch.closed(){
                                    i.assets.retain(|x|!Arc::ptr_eq(x,&a));
                                    work.retry.push_back(ri);
                                }else{
                                    still.push((ri,a));
                                }
                            }
                            work.shared_pending=still;
                            if !work.retry.is_empty(){
                                continue;
                            }
                        }
                        if i.probe.queued.is_none(){i.probe.queued=i.probe.last_step;}
                        if i.assets.iter().all(|a|a.ready.load(Ordering::Acquire)){
                            i.uploaded=true;
                            i.facts=Some((std::mem::take(&mut work.plan.bindings),std::mem::take(&mut work.plan.programs)));
                            // bank_template P3 (S2): the store no longer keeps the window payload alive.
                            if let Some(s)=i.source.take(){self.defer_source(s);}
                            i.probe.note("uploaded");
                            if self.loading.load(Ordering::Relaxed){ // loadperf timing only
                                let ms=|ns:u64|ns as f64/1e6;
                                let span=|a:Option<std::time::Instant>,b:Option<std::time::Instant>|match(a,b){(Some(a),Some(b))=>b.saturating_duration_since(a).as_secs_f64()*1e3,_=>-1.};
                                println!("906 primeline t {:.0} upload done window id {}: staging {:.0} ms from its first step, then {:.0} ms until its copies finished; {} creates {:.0} ms (max {:.1}), {} stages {:.0} ms (max {:.1}), {} steps {:.0} ms, {} flights, outcomes {:?}",crate::world_limits::t_ms(),job.id,span(i.probe.first,i.probe.queued),span(i.probe.queued,i.probe.last_step),i.probe.creates,ms(i.probe.create_ns),ms(i.probe.create_max_ns),i.probe.stages_timed,ms(i.probe.stage_ns),ms(i.probe.stage_max_ns),i.probe.steps,ms(i.probe.step_ns),i.probe.flights_drained,i.probe.counts);
                            }
                        }
                        else{
                            let unready=i.assets.iter().find(|a|!a.ready.load(Ordering::Acquire)).map(|a|(a.owner,a.cancelled.load(Ordering::Acquire),a.outstanding.load(Ordering::Acquire)));
                            if let Some((owner,cancelled,outstanding))=unready{
                                i.probe.wait_owner=owner;i.probe.wait_cancelled=cancelled;i.probe.wait_outstanding=outstanding;
                            }
                            i.work=Some(work);
                            i.probe.note("all queued, awaiting ready");
                        }
                        return Ok(());
                    }
                    if work.current.is_none(){
                        let (res_idx,from_retry)=if let Some(ri)=work.retry.front().copied(){(ri,true)}else{(work.resource,false)};
                        let p=&work.plan.resources[res_idx];
                        let _gate=self.create_gate.lock().unwrap_or_else(|e| e.into_inner());
                        let old=self.cache.lock().unwrap().get(&p.key).and_then(Weak::upgrade);
                        if let Some(asset)=old.filter(|a| a.ready.load(Ordering::Acquire) || (!a.owner_epoch.closed() && (!no_hol || !a.cancelled.load(Ordering::Acquire)))){
                            if asset.ready.load(Ordering::Acquire){
                                i.assets.push(asset);
                                if from_retry{work.retry.pop_front();}else{work.resource+=1;}
                                i.probe.note("shared ready");
                                did_res+=1;
                                if did_res>=max_res{
                                    i.work=Some(work);
                                    return Ok(());
                                }
                                continue;
                            }
                            if no_hol{
                                i.assets.push(asset.clone());
                                work.shared_pending.push((res_idx,asset));
                                if from_retry{work.retry.pop_front();}else{work.resource+=1;}
                                i.probe.note("shared deferred");
                                did_res+=1;
                                if did_res>=max_res{
                                    i.work=Some(work);
                                    return Ok(());
                                }
                                continue;
                            }
                            i.probe.wait_owner=asset.owner;i.probe.wait_cancelled=asset.cancelled.load(Ordering::Acquire);i.probe.wait_outstanding=asset.outstanding.load(Ordering::Acquire);
                            i.work=Some(work);
                            i.probe.note("shared not ready (waits on owner)");
                            return Ok(());
                        }
                        let t_create=std::time::Instant::now();
                        let created=self.create(p,job.id,&job.owner_epoch)?;
                        let ns=t_create.elapsed().as_nanos() as u64;
                        i.probe.create_ns+=ns;i.probe.creates+=1;i.probe.create_max_ns=i.probe.create_max_ns.max(ns);
                        let Some(asset)=created else{
                            i.work=Some(work);
                            if did_res==0{i.probe.note("destination ledger full");}
                            return Ok(());
                        };
                        self.cache.lock().unwrap().insert(p.key.clone(),Arc::downgrade(&asset));
                        i.assets.push(asset.clone());
                        if from_retry{work.retry.pop_front();}else{work.resource+=1;}
                        work.active_resource=res_idx;
                        work.current=Some(asset);
                        i.probe.note("created");
                    }
                    if i.stages.len()>=self.limits.batch_copies{
                        i.work=Some(work);
                        i.probe.note("batch full (frame thread has not taken stages)");
                        return Ok(());
                    }
                    let p=&work.plan.resources[work.active_resource];
                    let asset=work.current.as_ref().unwrap().clone();
                    // loadperf build 14: while the scene loads its start windows a step stages up to
                    // `step_copies` copies of the resource (one otherwise, as before).
                    let burst=if loading_on{step_copies()}else{1};
                    let pack_open=job.priority.foreground()||(no_hol&&loading_on);
                    let mut staged_now=0;
                    while work.copy<p.copies.len()&&staged_now<burst&&(staged_now==0||i.stages.len()<self.limits.batch_copies){
                        let t_stage=std::time::Instant::now();
                        let staged=self.stage(asset.clone(),&p.copies[work.copy],pack_open,&mut i.open_staging)?;
                        let ns=t_stage.elapsed().as_nanos() as u64;
                        i.probe.stage_ns+=ns;i.probe.stages_timed+=1;i.probe.stage_max_ns=i.probe.stage_max_ns.max(ns);
                        match staged{
                            Some(stage)=>{
                                if i.stages.is_empty() { i.oldest_stage = Some(std::time::Instant::now()); }
                                i.stages.push_back(stage);
                                work.copy+=1;
                                staged_now+=1;
                                i.probe.note("staged");
                            }
                            ,None if staged_now==0=>{
                                i.work=Some(work);
                                if did_res==0{i.probe.note("staging ledger full");}
                                return Ok(());
                            }
                            ,None=>{
                                i.work=Some(work);
                                return Ok(());
                            }
                        }
                    }
                    if work.copy==p.copies.len(){
                        asset.queued_all.store(true,Ordering::Release);
                        if asset.outstanding.load(Ordering::Acquire)==0{
                            asset.ready.store(true,Ordering::Release);
                        }
                        work.copy=0;
                        work.current=None;
                        did_res+=1;
                        if did_res<max_res&&i.stages.len()<self.limits.batch_copies{
                            continue;
                        }
                    }
                    i.work=Some(work);
                    return Ok(());
                }
            }
            )();
            if let Err(e)=result{
                if !cancelled_during_close(&e, job.owner_epoch.closed(), || i.token.check()) {
                    job.owner_epoch.fail(format!("upload window {}: {e}", job.id));
                }
                i.error=Some(e.to_string());
            }
        }
        let done=i.flights.is_empty()&&i.retire.iter().all(|r|r.load(Ordering::Acquire));
        !(job.clients.load(Ordering::Acquire)==0&&done)
    }
}
struct Lease{
    state:Arc<WindowState>
}
impl Lease{
    fn new(state:Arc<WindowState>)->Self{
        state.clients.fetch_add(1,Ordering::AcqRel);
        Self{
            state
        }
    }
}
impl Drop for Lease{
    fn drop(&mut self){
        self.state.clients.fetch_sub(1,Ordering::AcqRel);
    }
}
pub struct Pending{
    lease:Lease
}
pub struct UploadedWindow{
    lease:Lease
}
/// Non-owning sample of an uploaded window's external leases.
pub struct WindowLeaseProbe(Weak<WindowState>);
impl WindowLeaseProbe {
    pub fn clients(&self) -> usize {
        self.0.upgrade().map_or(0, |state| state.clients.load(Ordering::Acquire))
    }
}
pub struct Retiring{
    _lease:Lease,done:Arc<AtomicBool>
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum DrawStatus{
    HoldMissingOriginalShaderFactoryCurrentFrameAndCoverage
}
impl UploadedWindow{
    pub fn observe_leases(&self) -> WindowLeaseProbe {
        WindowLeaseProbe(Arc::downgrade(&self.lease.state))
    }
    pub fn draw_status(&self)->DrawStatus{
        DrawStatus::HoldMissingOriginalShaderFactoryCurrentFrameAndCoverage
    }
    pub fn resource_count(&self)->usize{
        self.lease.state.inner.lock().unwrap().assets.len()
    }
}
#[derive(Clone)]
pub struct UploadQueue{
    owner_epoch: UploadOwner,
    priority: UploadPriority,
    store:Arc<Store>
}
/// Holds the app's validated physical store. Each Scene gets a fresh queue wrapper and window epoch.
#[derive(Default)]
pub struct RetainedStore(Mutex<Option<Arc<Store>>>);
impl RetainedStore {
    pub fn limits_for_host(&self, requested: Limits) -> std::result::Result<Limits, String> {
        let slot=self.0.lock().map_err(|_|"app upload retention poisoned")?;
        match slot.as_ref() {
            Some(store) => store.limits.for_retained_app(requested),
            None => requested.check().map(|()| requested),
        }.map_err(|error| error.to_string())
    }

    pub fn bind(&self,q:&UploadQueue)->std::result::Result<(),String>{
        q.store.healthy().map_err(|e|e.to_string())?;
        let mut slot=self.0.lock().map_err(|_|"app upload retention poisoned")?;
        if let Some(old)=slot.as_ref(){
            if !Arc::ptr_eq(old,&q.store){return Err("app upload store identity changed".into());}
        }else{*slot=Some(q.store.clone());}
        q.reset_for_session();
        Ok(())
    }
    pub fn status(&self)->std::result::Result<(),String>{
        let slot=self.0.lock().map_err(|_|"app upload retention poisoned")?;
        let Some(s)=slot.as_ref() else{return Ok(())};
        let error=s.poll_error.lock().map_err(|_|"app upload worker status poisoned")?.clone();
        error.map_or(Ok(()),Err)
    }
}
impl UploadQueue{
    /// Uses the ACTUAL shared wgpu objects; never requests another adapter/device.
    /// # Safety
    /// Caller proves Queue belongs to Device and generation is the current device
    /// generation. DeviceHealth must cover sticky uncaptured errors/device loss.
    pub unsafe fn new(device:wgpu::Device,queue:wgpu::Queue,generation:u64,health:Arc<dyn DeviceHealth>,limits:Limits)->Result<Self>{
        if generation==0{
            return Err(bad("unknown device generation"));
        }
        Ok(Self{
            owner_epoch: UploadOwner::default(),
            priority: UploadPriority::Fixed(false),
            store:Store::shared(device,queue,generation,health,limits,UploadScope::CompleteWindow)?
        }
        )
    }
    /// Same actual shared device ownership, restricted to one admitted source
    /// domain scope. One device keeps exactly one scope/budget domain.
    /// # Safety
    /// Identical to [`UploadQueue::new`].
    pub unsafe fn new_scoped(device:wgpu::Device,queue:wgpu::Queue,generation:u64,health:Arc<dyn DeviceHealth>,limits:Limits,scope:UploadScope)->Result<Self>{
        if generation==0{
            return Err(bad("unknown device generation"));
        }
        Ok(Self{
            owner_epoch: UploadOwner::default(),
            priority: UploadPriority::Fixed(false),
            store:Store::shared(device,queue,generation,health,limits,scope)?
        }
        )
    }
    /// Give an explicitly selected scene a bounded burst per background-worker visit.
    /// The shared store, submit budgets, resource identity and completion checks stay the same.
    pub fn for_foreground_window(mut self) -> Self {
        self.priority = UploadPriority::Fixed(true);
        self
    }
    /// Apply this scene's live selection only to windows admitted through this queue handle.
    pub fn for_scene_window(mut self, priority: SceneUploadPriority) -> Self {
        self.priority = UploadPriority::Scene(priority);
        self
    }
    pub fn for_attached_host(mut self) -> Result<Self> {
        self.owner_epoch = crate::host_jobs::uploads();
        let poll_error = self.store.poll_error.clone();
        let health = self.store.health.clone();
        self.owner_epoch.watch(move || {
            health.check().map_err(|e|e.to_string())?;
            match poll_error.lock().map_err(|_|"upload worker status poisoned".to_string())?.as_ref() {
                Some(e) => Err(e.clone()), None => Ok(()),
            }
        }).map_err(bad)?;
        Ok(self)
    }
    fn check_epoch(&self, state: &WindowState) -> Result<()> {
        if self.owner_epoch.same(&state.owner_epoch) { Ok(()) } else { Err(bad("foreign upload host generation")) }
    }
    pub fn scope(&self)->UploadScope{
        self.store.scope
    }
    /// Exclude this store's upload submissions until the guard is dropped. If a
    /// batch already owns admission, retry at the next frame boundary. Staging
    /// and completion can continue, and other queue users must be drained separately.
    pub fn try_pause_submissions(&self) -> Option<std::sync::MutexGuard<'_, ()>> {
        match self.store.submissions.try_lock() {
            Ok(guard) => Some(guard),
            // The lock carries no state to repair if its owner unwinds.
            Err(std::sync::TryLockError::Poisoned(error)) => Some(error.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }
    fn flush_foreground(&self, state: &Arc<WindowState>, progressed: bool, loading: bool) {
        let Ok(mut inner) = state.inner.lock() else { return; };
        if inner.error.is_some() || inner.stages.is_empty() || state.clients.load(Ordering::Acquire) == 0 {
            return;
        }
        let full = inner.stages.len() >= self.store.limits.batch_copies;
        let aged = inner.oldest_stage.is_some_and(|start| start.elapsed() >= FOREGROUND_BATCH_LATENCY);
        let bytes: u64 = inner.stages.iter().map(|stage| stage.copy.staging_bytes).sum();
        // A loading batch is larger (no frame is presented yet, the submit cost is per batch).
        let (min_bytes, time_ms, max_bytes) = if loading { (LOADING_BATCH_BYTES, 12, 128 << 20) } else { (FOREGROUND_BATCH_BYTES, 3, 20 << 20) };
        let done_staging = upload_no_hol_on()
            && inner.work.as_ref().is_some_and(|w| {
                w.current.is_none() && w.retry.is_empty() && w.resource == w.plan.resources.len()
            });
        if progressed && !full && !aged && !done_staging && bytes < min_bytes { return; }
        let result = (|| {
            inner.token.check()?;
            self.store.healthy()?;
            let mut budget = UploadBudget::priming(Duration::from_millis(time_ms), max_bytes, self.store.limits.chunk_bytes)?;
            inner.open_staging.take();
            self.submit_stages(state, &mut inner, &mut budget)
        })();
        if let Err(error) = result {
            record_upload_error(&state.owner_epoch, &state.clients, inner.token.check().is_ok(), || format!("foreground upload window {}: {error}", state.id));
            inner.error = Some(error.to_string());
        }
    }

    fn submit_stages(&self, state: &Arc<WindowState>, i: &mut Inner, budget: &mut UploadBudget) -> Result<()> {
        // Leave the staged copies and the caller's budget intact during reconfiguration.
        let Some(_submission) = self.try_pause_submissions() else {
            return Ok(());
        };
        // The window can lose its last external lease while waiting on the submission
        // gate. Recheck under that gate, before any budget reservation or GPU command.
        self.check_epoch(state)?;
        let Ok(call) = state.owner_epoch.enter() else { return Ok(()); };
        if state.clients.load(Ordering::Acquire) == 0 { return Ok(()); }
        let mut stages=Vec::new();
        while stages.len()<self.store.limits.batch_copies{
            let Some(front)=i.stages.front()else{
                break
            }
            ;
            if !budget.try_chunk(front.copy.staging_bytes,Duration::from_nanos(self.store.limits.copy_estimate_ns)){
                if stages.is_empty(){i.probe.budget_refusals+=1;}
                break;
            }
            stages.push(i.stages.pop_front().unwrap());
        }
        if stages.is_empty(){
            return Ok(());
        }
        // loadperf Report 87: seal any active OpenStaging page referenced by this batch before
        // encoding copies (guards frame-thread poll() submissions after loading-phase packing).
        if i.open_staging.as_ref().is_some_and(|open| stages.iter().any(|s| Arc::ptr_eq(&s.allocation, &open.allocation))) {
            i.open_staging.take();
        }
        let phase=Arc::new(Completion::default());
        i.flights.push(Flight{
            phase:phase.clone(),stages
        }
        );
        let f=i.flights.last().unwrap();
        let mut encoded_count=0usize;
        let encoded=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
            let mut encoder=self.store.device.create_command_encoder(&wgpu::CommandEncoderDescriptor{
                label:Some("original-map-batch")
            }
            );
            for stage in &f.stages{
                if !budget.has_time(){break;}
                let raw=stage.asset.raw.lock().unwrap();
                match(raw.as_ref().unwrap(),&stage.copy.destination){
                    (Raw::Buffer(dst),Destination::Buffer{
                        offset
                    }
                    )=>encoder.copy_buffer_to_buffer(&stage.allocation.buffer,stage.source_offset,&dst.buffer,dst.offset+*offset,stage.copy.staging_bytes),(Raw::Texture(dst),Destination::Texture{
                        mip,origin,extent
                    }
                    )=>encoder.copy_buffer_to_texture(wgpu::TexelCopyBufferInfo{
                        buffer:&stage.allocation.buffer,layout:wgpu::TexelCopyBufferLayout{
                            offset:stage.source_offset,bytes_per_row:Some(stage.copy.pitch),rows_per_image:Some(stage.copy.rows)
                        }
                    }
                    ,wgpu::TexelCopyTextureInfo{
                        texture:dst,mip_level:*mip,origin:wgpu::Origin3d{
                            x:origin[0],y:origin[1],z:origin[2]
                        }
                        ,aspect:wgpu::TextureAspect::All
                    }
                    ,wgpu::Extent3d{
                        width:extent[0],height:extent[1],depth_or_array_layers:extent[2]
                    }
                    ),_=>panic!("typed original copy role mismatch")
                }
                encoded_count+=1;
            }
            if encoded_count==0{return;}
            let commands=encoder.finish();
            let receipt = call.callback();
            phase.enter_submit();
            self.store.queue.submit([commands]);
            crate::submit_log::submitted(&self.store.queue,"store",f.stages[..encoded_count].iter().map(|s|s.copy.staging_bytes).sum());
            phase.returned();
            let signal=phase.clone();
            self.store.queue.on_submitted_work_done(move||{
                signal.callback();
                receipt.complete();
            }
            );
        }
        ));
        if encoded.is_ok(){i.probe.polled_copies+=encoded_count as u64;let deferred=i.flights.last_mut().unwrap().stages.split_off(encoded_count);for stage in deferred.into_iter().rev(){i.stages.push_front(stage);}if encoded_count==0{phase.fail_unsubmitted();}}
        if encoded.is_err(){
            for stage in &i.flights.last().unwrap().stages{
                stage.asset.cancelled.store(true,Ordering::Release);
            }
            phase.fail_unsubmitted();
            state.owner_epoch.fail(format!("copy encode/submit panic on upload window {}",state.id));
            i.error=Some("copy encode/submit panic; unknown submitted custody retained".into());
            return Err(bad(i.error.clone().unwrap()));
        }
        if i.stages.is_empty() { i.oldest_stage = None; }
        Ok(())
    }
    /// Share this store's admission with a worker submitting on the same device
    /// and queue. Hold the lock through submission and completion registration,
    /// then release it before waiting for GPU completion.
    pub fn submission_gate(&self) -> Arc<Mutex<()>> {
        Arc::clone(&self.store.submissions)
    }
    /// 900b: device allocations the store made so far [buffers, textures, staging].
    pub fn alloc_stats(&self)->[u64;3]{std::array::from_fn(|k|self.store.allocs[k].load(Ordering::Relaxed))}
    /// 908: retired-resource pool [entries, device bytes, byte bound].
    /// arrow A0: upload staging buffers kept for reuse [count, bytes].
    pub fn staging_pool_stats(&self)->[u64;2]{self.store.staging_pool.lock().map(|p|[p.len() as u64,p.iter().map(|b|b.size()).sum()]).unwrap_or([0,0])}
    pub fn pool_stats(&self)->[u64;3]{let (n,b)=self.store.resource_pool.lock().map(|p|(p.len() as u64,p.iter().map(|(_,r)|raw_bytes(r)).sum())).unwrap_or((0,0));[n,b,self.store.pool_cap_bytes.load(Ordering::Relaxed)]}
    /// idle (root 16:55, r42 #5 / #11; AUTHORED host policy): call once per frame with
    /// `idle` = no upload pending. After IDLE_TRIM_S of continuous idle (D2R_IDLE_TRIM_S), once per
    /// idle stretch: the retired-resource pool is emptied (D2R_POOL_IDLE_TRIM=0 keeps it) and every
    /// wholly free arena chunk is released, the prewarmed ones included (D2R_ARENA_IDLE_TRIM=0
    /// keeps them). The next upload creates what it needs again (create cost, no re-read).
    /// Returns the trim receipt when a trim ran.
    pub fn idle_tick(&self,idle:bool)->Option<serde_json::Value>{
        let s=&self.store;
        if !idle {
            s.restart_idle_timer();
            return None;
        }
        {
            let mut st=s.idle.lock().ok()?;
            let since=*st.0.get_or_insert_with(std::time::Instant::now);
            if st.1||since.elapsed()<idle_trim_after(){return None;}
            st.1=true;
        }
        Some(self.trim_idle(idle_trim_switch("D2R_POOL_IDLE_TRIM"),idle_trim_switch("D2R_ARENA_IDLE_TRIM")))
    }
    /// Resume the normal idle trimming policy after a low-memory consumer closes.
    /// Only final returns from pre-existing windows can restart this request's timer.
    pub fn rearm_idle_after_close(&self) {
        let cutoff = self.store.next.load(Ordering::Acquire);
        self.store.idle_rearm_before.fetch_max(cutoff, Ordering::AcqRel);
        self.store.restart_idle_timer();
    }
    /// Mark existing window allocations for release after their last actual lease/fence.
    /// Run the initial idle sweep on the store worker. A delayed asset return observes
    /// the same cutoff even after the menu closes or memory pressure subsides.
    pub fn reclaim_under_pressure(&self) {
        let next_window = self.store.next.load(Ordering::Acquire);
        self.store.discard_before.fetch_max(next_window, Ordering::AcqRel);
        self.store.cleanup.lock().unwrap().push_back(Cleanup::TrimIdle);
    }
    pub fn cleaned(&self) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        self.store.cleanup.lock().unwrap().push_back(Cleanup::Passed(flag.clone()));
        flag
    }
    /// idle: empties the retired-resource pool (`pool`) and releases wholly free arena chunks
    /// (`arena`, keep count reset to 0). Freed resources drop after the locks are released.
    pub fn trim_idle(&self,pool:bool,arena:bool)->serde_json::Value{
        let s=&self.store;
        let pooled:Vec<(PoolKey,Raw)>=if pool{s.resource_pool.lock().map(|mut p|std::mem::take(&mut *p)).unwrap_or_default()}else{Vec::new()};
        let pool_bytes:u64=pooled.iter().map(|(_,r)|raw_bytes(r)).sum();
        let mut chunks:Vec<ArenaChunk>=Vec::new();
        if arena{
            if let Ok(mut arenas)=s.arenas.lock(){
                for a in arenas.iter_mut(){
                    a.keep=0;
                    let (free,used):(Vec<ArenaChunk>,Vec<ArenaChunk>)=std::mem::take(&mut a.chunks).into_iter().partition(|k|k.free_bytes()==k.buffer.size());
                    a.chunks=used;chunks.extend(free);
                }
            }
        }
        let arena_bytes:u64=chunks.iter().map(|k|k.buffer.size()).sum();
        let receipt=serde_json::json!({"pool_entries":pooled.len(),"pool_bytes":pool_bytes,"arena_chunks":chunks.len(),"arena_bytes":arena_bytes,"pool":pool,"arena":arena});
        drop(pooled);drop(chunks);
        receipt
    }
    /// 900c: [arena chunks, arena bytes, arena free bytes, pooled textures].
    pub fn arena_stats(&self)->[u64;4]{
        let (mut c,mut b,mut f)=(0,0,0);
        if let Ok(a)=self.store.arenas.lock(){for k in a.iter().flat_map(|a|&a.chunks){c+=1;b+=k.buffer.size();f+=k.free_bytes();}}
        [c,b,f,self.store.resource_pool.lock().map(|p|p.len() as u64).unwrap_or(0)]
    }
    /// 900c, loading time only: the staging ring filled to its pool cap.
    /// loadperf build 57: releases `staging_pool` while creating buffers so concurrent upload
    /// threads do not stall behind `device.create_buffer(mapped_at_creation: true)`.
    pub fn prewarm_staging(&self)->Result<u64>{
        let s=&self.store;
        let cap=staging_ring_cap(&s.limits);
        let need={
            let pool=s.staging_pool.lock().map_err(|_|bad("staging pool poisoned"))?;
            cap.saturating_sub(pool.len())
        };
        if need==0{return Ok(0);}
        let mut created=Vec::with_capacity(need);
        for _ in 0..need{
            created.push(s.device.create_buffer(&wgpu::BufferDescriptor{label:Some("original-map-staging-prewarm"),size:s.limits.chunk_bytes,usage:wgpu::BufferUsages::COPY_SRC|wgpu::BufferUsages::MAP_WRITE,mapped_at_creation:true}));
        }
        let mut bytes=0;
        let mut excess=Vec::new();
        {
            let mut pool=s.staging_pool.lock().map_err(|_|bad("staging pool poisoned"))?;
            for b in created{
                if pool.len()<cap{
                    pool.push(b);
                    bytes+=s.limits.chunk_bytes;
                }else{
                    excess.push(b);
                }
            }
        }
        drop(excess);
        Ok(bytes)
    }
    /// 900c, loading time only: fills the shape-keyed destination texture pool so
    /// that every texture identity of the route catalogue finds a free texture of
    /// its shape. `declarations`: the catalogue's original asset declarations (one
    /// per distinct identity, with their `shape`). Per shape the pool is filled to
    /// (identities of that shape + `spare`) minus the store's live and pooled
    /// textures of that shape, within `max_bytes`. Returns a receipt.
    pub fn prewarm_textures(&self,declarations:&[serde_json::Value],spare:usize,max_bytes:Option<u64>)->Result<serde_json::Value>{
        let s=&self.store;
        let mut want:Vec<(ShapeKey,usize)>=Vec::new();
        fn bump(v:&mut Vec<(ShapeKey,usize)>,k:ShapeKey){match v.iter_mut().find(|e|e.0==k){Some(e)=>e.1+=1,None=>v.push((k,1))}}
        fn count(v:&[(ShapeKey,usize)],k:&ShapeKey)->usize{v.iter().find(|e|e.0==*k).map_or(0,|e|e.1)}
        // b3ring S1b: resident ring slots (0 bytes) take no pool texture.
        for d in declarations{if d["bytes"].as_u64()==Some(0){continue;}bump(&mut want,ShapeKey::of(&texture_desc_of(d)?));}
        let mut have:Vec<(ShapeKey,usize)>=Vec::new();
        for (k,_) in s.resource_pool.lock().map_err(|_|bad("resource pool poisoned"))?.iter(){if let PoolKey::Texture(e,m,f,d)=k{bump(&mut have,ShapeKey(e.width,e.height,e.depth_or_array_layers,*m,*f,*d));}}
        let live:Vec<Arc<Asset>>=s.cache.lock().map_err(|_|bad("cache poisoned"))?.values().filter_map(Weak::upgrade).collect();
        for a in live.iter().filter(|a|a.resident.is_none()){if let Ok(r)=a.raw.lock(){if let Some(Raw::Texture(t))=r.as_ref(){bump(&mut have,ShapeKey(t.width(),t.height(),t.depth_or_array_layers(),t.mip_level_count(),t.format(),t.dimension()));}}}
        drop(live);
        let (mut bytes,mut created,mut skipped)=(0u64,0usize,0usize);
        let mut shapes=vec![];
        for (k,n) in &want{
            let need=(n+spare).saturating_sub(count(&have,k));
            let each=k.bytes();
            let mut made=0;
            for _ in 0..need{
                if max_bytes.is_some_and(|m|bytes+each>m)||s.resource_pool.lock().map(|p|p.len()>=RESOURCE_POOL_CAP).unwrap_or(true){skipped+=need-made;break;}
                let size=wgpu::Extent3d{width:k.0,height:k.1,depth_or_array_layers:k.2};
                let t=s.device.create_texture(&wgpu::TextureDescriptor{label:Some("original-map900c-prewarm"),size,mip_level_count:k.3,sample_count:1,dimension:k.5,format:k.4,usage:wgpu::TextureUsages::TEXTURE_BINDING|wgpu::TextureUsages::COPY_DST|wgpu::TextureUsages::COPY_SRC,texture_binding_view_dimension: None, view_formats:&[]});
                // 908: the prewarmed set raises the pool's byte bound by its own bytes.
                s.pool_cap_bytes.fetch_add(raw_bytes(&Raw::Texture(t.clone())),Ordering::Relaxed);
                s.resource_pool.lock().map_err(|_|bad("resource pool poisoned"))?.push((PoolKey::Texture(size,k.3,k.4,k.5),Raw::Texture(t)));
                bytes+=each;made+=1;
            }
            created+=made;
            shapes.push(serde_json::json!([format!("{}x{}x{} mips {} {:?} {:?}",k.0,k.1,k.2,k.3,k.4,k.5),n,count(&have,k),made]));
        }
        s.healthy()?;
        Ok(serde_json::json!({"identities":declarations.len(),"spare_per_shape":spare,"created":created,"bytes":bytes,"skipped_for_budget":skipped,"max_bytes":max_bytes,"shapes [shape, identities, live+pooled before, created]":shapes}))
    }
    /// 900c, loading time only: arena capacity per buffer usage class for `copies`
    /// windows of the largest per-class buffer bytes among `sources` (scoped plans),
    /// within `max_bytes` (all classes scaled down together when over). Chunk size:
    /// a quarter of the class target, at least the largest buffer, at most
    /// ARENA_CHUNK_MAX / the device limit. Returns a receipt.
    pub fn prewarm_buffers(&self,sources:&[&RendererPrepared],copies:usize,max_bytes:Option<u64>)->Result<serde_json::Value>{
        let s=&self.store;
        let requested=copies;
        let copies=arena_prewarm_copies(copies);
        let mut per:BTreeMap<[u32; 2],(wgpu::BufferUsages,u64,u64)>=BTreeMap::new();
        for src in sources{
            let plan=UploadPlan::build_scoped((*src).clone(),s.limits,s.scope)?;
            let mut win:BTreeMap<[u32; 2],(wgpu::BufferUsages,u64,u64)>=BTreeMap::new();
            for r in &plan.resources{
                let Data::Buffer{role,..}=&r.data else{continue};
                let u=role_usage(*role);
                let e=win.entry(u.bits().0).or_insert((u,0,0));
                e.1+=align(r.bytes,ARENA_ALIGN)?;e.2=e.2.max(r.bytes);
            }
            for (k,(u,b,m)) in win{let e=per.entry(k).or_insert((u,0,0));e.1=e.1.max(b);e.2=e.2.max(m);}
        }
        let total:u64=per.values().map(|v|v.1*copies as u64).sum();
        let scale=match max_bytes{Some(m) if total>m=>m as f64/total as f64,_=>1.0};
        // loadperf build 57: plan the needed arena chunks under `arenas.lock()`, allocate the GPU
        // buffers outside the lock so concurrent upload threads never stall on `arena_range`, then
        // insert the created chunks under the lock.
        let mut plan_classes:Vec<(wgpu::BufferUsages,u64,u64,u64,u64,usize)>=Vec::new();
        {
            let mut arenas=s.arenas.lock().map_err(|_|bad("buffer arena poisoned"))?;
            for (u,b,largest) in per.values(){
                let target=((b*copies as u64) as f64*scale) as u64;
                let i=match arenas.iter().position(|a|a.usage==*u){Some(i)=>i,None=>{arenas.push(Arena{usage:*u,chunk_bytes:s.chunk_cap(ARENA_CHUNK_DEFAULT),chunks:Vec::new(),keep:0});arenas.len()-1}};
                let a=&mut arenas[i];
                a.chunk_bytes=s.chunk_cap((target/4).max(align(*largest,ARENA_ALIGN)?));
                let have:u64=a.chunks.iter().map(|k|k.buffer.size()).sum();
                let need=if have<target{((target-have).div_ceil(a.chunk_bytes)) as usize}else{0};
                plan_classes.push((*u,*b,*largest,target,a.chunk_bytes,need));
            }
        }
        let mut built_chunks:Vec<Vec<ArenaChunk>>=Vec::with_capacity(plan_classes.len());
        for &(u,_,_,_,chunk_bytes,need) in &plan_classes{
            let mut v=Vec::with_capacity(need);
            for _ in 0..need{
                v.push(ArenaChunk::new(&s.device,u,chunk_bytes));
            }
            built_chunks.push(v);
        }
        let mut out=vec![];let mut bytes=0;let mut excess=Vec::new();
        {
            let mut arenas=s.arenas.lock().map_err(|_|bad("buffer arena poisoned"))?;
            for ((u,b,largest,target,chunk_bytes,_),chunks) in plan_classes.into_iter().zip(built_chunks){
                let i=match arenas.iter().position(|a|a.usage==u){Some(i)=>i,None=>{arenas.push(Arena{usage:u,chunk_bytes,chunks:Vec::new(),keep:0});arenas.len()-1}};
                let a=&mut arenas[i];
                let mut have:u64=a.chunks.iter().map(|k|k.buffer.size()).sum();
                let mut made=0;
                for ch in chunks{
                    if have<target{
                        let sz=ch.buffer.size();
                        a.chunks.push(ch);
                        have+=sz;bytes+=sz;made+=1;
                    }else{
                        excess.push(ch);
                    }
                }
                a.keep=a.keep.max(a.chunks.len());
                out.push(serde_json::json!({"usage":format!("{u:?}"),"window_max_bytes":b,"largest":largest,"target":target,"chunk_bytes":a.chunk_bytes,"chunks_created":made,"capacity":have}));
            }
        }
        drop(excess);
        s.healthy()?;
        Ok(serde_json::json!({"windows_measured":sources.len(),"copies":copies,"copies_requested":requested,"scale":scale,"max_bytes":max_bytes,"bytes":bytes,"classes":out}))
    }
    pub fn accounting(&self)->Accounting{
        *self.store.ledger.state.lock().unwrap()
    }
    pub fn actual_allocator_report(&self)->Option<wgpu::AllocatorReport>{
        self.store.device.generate_allocator_report()
    }
    /// Progress of one pending upload
    /// as the background thread sees it (resources and copies done, queued stages, flights, the
    /// last step outcome and per-outcome counts, a waited-on owner) plus store-wide ledger state.
    /// Eager upload-thread stepping on/off (see `Store::eager`).
    /// The viewer turns it on before the first presented frame and off with the first frame.
    pub fn set_eager(&self,on:bool){self.store.eager.store(on,Ordering::Release);}
    /// loadperf build 10: while on (the scene primes its start windows before the first resident frame), the
    /// upload thread seals and submits its own batches instead of staging one batch per window and waiting for the
    /// frame thread to take it. Profile of build 9: of 1.5 s of priming the upload thread worked 0.7 s; the rest
    /// was this hand-over (sleeps, the window lock, one batch per pump). The frame thread still submits what it
    /// finds staged; budgets, resource identity and completion checks are the same.
    pub fn set_loading(&self,on:bool){
        self.store.loading.store(on,Ordering::Release);
        if on{self.store.start_loading_helpers();}
    }
    /// Clears transient per-session upload pacing flags (`eager`, `loading`, `pending_rounds`)
    /// and restarts the idle trim timer when binding a new scene to a retained store.
    pub fn reset_for_session(&self) {
        self.set_eager(false);
        self.set_loading(false);
        self.set_pending_rounds(false);
        self.store.restart_idle_timer();
    }
    /// Eager rounds step uploading windows, not uploaded ones (see
    /// `Store::pending_rounds`). Off by default.
    pub fn set_pending_rounds(&self,on:bool){self.store.pending_rounds.store(on,Ordering::Release);}
    pub fn pending_progress(&self,p:&Pending)->serde_json::Value{
        let s=&p.lease.state;
        let in_queue=self.store.windows.lock().map(|q|q.iter().any(|w|Arc::ptr_eq(w,s))).unwrap_or(false);
        let queue_len=self.store.windows.lock().map(|q|q.len()).unwrap_or(0);
        let acc=self.accounting();
        let Ok(i)=s.inner.lock() else{return serde_json::json!({"id":s.id,"error":"upload state poisoned"})};
        let (resources,copy,copies)=match &i.work{
            Some(w)=>{
                let total:usize=w.plan.resources.iter().map(|r|r.copies.len()).sum();
                let done:usize=w.plan.resources.iter().take(w.resource).map(|r|r.copies.len()).sum::<usize>()+w.copy;
                ([w.resource,w.plan.resources.len()],[w.copy,w.plan.resources.get(w.resource).map_or(0,|r|r.copies.len())],[done,total])
            }
            None=>([0,0],[0,0],[0,0])
        };
        let ready=i.assets.iter().filter(|a|a.ready.load(Ordering::Acquire)).count();
        serde_json::json!({
            "id":s.id,"clients":s.clients.load(Ordering::Acquire),"in_queue":in_queue,"queue_len":queue_len,
            "planned":i.work.is_some(),"uploaded":i.uploaded,"error":i.error,
            "resources":resources,"copy":copy,"copies":copies,"assets":[ready,i.assets.len()],
            "stages_queued":i.stages.len(),"stages_bytes":i.stages.iter().map(|st|st.copy.staging_bytes).sum::<u64>(),"flights":i.flights.len(),
            "flights_drained":i.probe.flights_drained,"steps":i.probe.steps,
            "stage_split":{"reserve_ms":self.store.stage_split[0].load(Ordering::Relaxed) as f64/1e6,"buffer_ms":self.store.stage_split[1].load(Ordering::Relaxed) as f64/1e6,"read_ms":self.store.stage_split[2].load(Ordering::Relaxed) as f64/1e6,"map_copy_ms":self.store.stage_split[3].load(Ordering::Relaxed) as f64/1e6,"calls":self.store.stage_split[4].load(Ordering::Relaxed),"rows":self.store.stage_split[5].load(Ordering::Relaxed),"bytes":self.store.stage_split[6].load(Ordering::Relaxed),"new_buffers":self.store.stage_split[7].load(Ordering::Relaxed)},
            "timing_ms":{"create":[i.probe.creates,i.probe.create_ns as f64/1e6,i.probe.create_max_ns as f64/1e6],"stage":[i.probe.stages_timed,i.probe.stage_ns as f64/1e6,i.probe.stage_max_ns as f64/1e6],"step":[i.probe.steps,i.probe.step_ns as f64/1e6,i.probe.step_max_ns as f64/1e6]},
            "last_step_ms_ago":i.probe.last_step.map(|t|t.elapsed().as_secs_f64()*1000.0),
            "last":i.probe.last,"counts":i.probe.counts,
            "wait_owner":i.probe.wait_owner,"wait_cancelled":i.probe.wait_cancelled,"wait_outstanding":i.probe.wait_outstanding,
            "polls":i.probe.polls,"polled_copies":i.probe.polled_copies,"budget_refusals":i.probe.budget_refusals,"poll_blocked":s.blocked.load(Ordering::Relaxed),
            "ledger":{"destination":[acc.destination_reserved,self.store.limits.destination_bytes],"entries":[acc.destination_entries,self.store.limits.resources],"staging":[acc.staging_reserved,self.store.limits.staging_bytes]},
            "live_windows":[self.store.live_windows.load(Ordering::Acquire),self.store.limits.windows]
        })
    }
}
// SAFETY: all resource data/layout work and final heavy drops are background;
// pre-submit custody is retained in WindowState; callbacks only signal flags.
// Actual queue completion is required before upload readiness. No draw/adoption
// is admitted because original factory/current-frame/coverage is still missing.
unsafe impl RenderQueue for UploadQueue{
    type Pending=Pending;
    type Resident=UploadedWindow;
    type Retiring=Retiring;
    fn identity(&self)->QueueIdentity{
        self.store.identity
    }
    fn begin(&mut self,source:RendererPrepared)->Result<Pending>{
        let _admitted = match self.owner_epoch.enter() {
            Ok(call) => call,
            Err(e) => { self.store.defer_source(source); return Err(bad(e)); }
        };
        let admission:Result<()>=(||{source.check()?;self.store.healthy()?;Ok(())})();
        if let Err(e)=admission{self.store.defer_source(source);return Err(e);}
        let mut jobs=match self.store.windows.lock(){Ok(j)=>j,Err(_)=>{self.store.defer_source(source);return Err(bad("upload window queue poisoned"));}};
        if self.store.live_windows.load(Ordering::Acquire)>=self.store.limits.windows{
            self.store.defer_source(source);
            // Withdrawn work can still be in this store's custody after the caller drops its handle.
            return Err(rt::Error::UploadCapacity);
        }
        let id=self.store.next.fetch_add(1,Ordering::AcqRel);
        self.store.live_windows.fetch_add(1,Ordering::AcqRel);
        let state=Arc::new(WindowState{
            owner_epoch: self.owner_epoch.clone(),
            priority: self.priority.clone(),
            id,store:self.store.clone(),clients:AtomicUsize::new(0),inner:Mutex::new(Inner{
                token:source.token(),source:Some(source),work:None,assets:Vec::new(),stages:VecDeque::new(),flights:Vec::new(),retire:Vec::new(),facts:None,error:None,uploaded:false,open_staging:None,oldest_stage:None,probe:Probe::default()
            }
            ),blocked:AtomicU64::new(0)
        }
        );
        let pending=Pending{
            lease:Lease::new(state.clone())
        }
        ;
        jobs.push_back(state);
        Ok(pending)
    }
    fn poll(&mut self,p:&mut Pending,budget:&mut UploadBudget)->Result<Option<UploadedWindow>>{
        same_owner(&self.store,&p.lease.state.store)?;
        self.check_epoch(&p.lease.state)?;
        let _call = self.owner_epoch.enter().map_err(bad)?;
        self.store.healthy()?;
        let state=&p.lease.state;
        let mut i=match state.inner.try_lock(){
            Ok(i)=>i,Err(std::sync::TryLockError::WouldBlock)=>{state.blocked.fetch_add(1,Ordering::Relaxed);return Ok(None)},Err(_)=>return Err(bad("upload state poisoned"))
        }
        ;
        i.probe.polls+=1;
        if let Some(e)=&i.error{
            return Err(bad(e.clone()));
        }
        i.token.check()?;
        if i.uploaded{
            return Ok(Some(UploadedWindow{
                lease:Lease::new(state.clone())
            }
            ));
        }
        if i.stages.is_empty() {
            return Ok(None);
        }
        // Foreground scene uploads make progress while the presentation thread
        // builds its targets. The worker seals its own bounded, ordered batches.
        if !state.priority.foreground() { self.submit_stages(state, &mut i, budget)?; }
        Ok(None)
    }
    fn coverage(&self,_:&[Window],_:&[(&Window,&UploadedWindow)])->Result<bool>{
        Ok(false)
    }
    fn begin_retire(&mut self,_:&Window,r:&UploadedWindow)->Result<Retiring>{
        if !Arc::ptr_eq(&self.store,&r.lease.state.store){
            return Err(bad("foreign actual upload device"));
        }
        self.check_epoch(&r.lease.state)?;
        let call = self.owner_epoch.enter().map_err(bad)?;
        self.store.healthy()?;
        let done=Arc::new(AtomicBool::new(false));
        r.lease.state.inner.lock().unwrap().retire.push(done.clone());
        let receipt = call.callback();
        let signal=done.clone();
        self.store.queue.on_submitted_work_done(move||{
            signal.store(true,Ordering::Release);
            receipt.complete();
        }
        );
        Ok(Retiring{
            _lease:Lease::new(r.lease.state.clone()),done
        }
        )
    }
    fn poll_retire(&mut self,r:&mut Retiring)->Result<bool>{
        same_owner(&self.store,&r._lease.state.store)?;
        self.check_epoch(&r._lease.state)?;
        let _call = self.owner_epoch.enter().map_err(bad)?;
        self.store.healthy()?;
        Ok(r.done.load(Ordering::Acquire))
    }
}
#[cfg(test)]
#[path="map_streaming_gpu_tests.rs"]
mod tests;
#[cfg(test)]
mod buffer_key_tests{
    /// mesh (user decision 2026-12-09): no load path reads buffer bytes for identity. Every source buffer
    /// key comes from `buffer_key`, which names the view by its stored upload identity; no consumer builds
    /// a buffer key from a view or byte content hash. (Structural: a prepared window needs the game files.)
    #[test]
    fn buffer_keys_hash_no_bytes(){
        let files=[
            ("map_streaming_gpu.rs",include_str!("map_streaming_gpu.rs")),
            ("map_draw.rs",include_str!("map_draw.rs")),
            ("map_standard.rs",include_str!("map_standard.rs")),
            ("map_terrain.rs",include_str!("map_terrain.rs")),
            ("map_bind_input_foliage.rs",include_str!("../../d2r-render-scene/src/map_bind_input_foliage.rs")),
            ("map_grass_height.rs",include_str!("../../d2r-render/src/map_grass_height.rs")),
        ];
        let open=["Key::Buffer","("].concat();
        for(name,src)in files{
            for(at,_)in src.match_indices(&open){
                let args=&src[at+open.len()..];
                let args=&args[..args.find(')').unwrap_or(args.len())];
                assert!(!args.contains("sha256")&&!args.contains("Sha256")&&!args.contains("digest"),"{name}: a buffer key from a content hash: {}",&src[at..at+open.len()+args.len()+1]);
            }
        }
        let src=include_str!("map_streaming_gpu.rs");
        let at=src.find("fn buffer_key(").unwrap();
        let body=&src[at..at+src[at..].find("
}").unwrap()];
        assert!(body.contains("upload_identity()")&&!body.contains("sha256"),"{body}");
        for(name,src)in &files[2..]{
            assert!(src.contains("buffer_key(v, role)"),"{name} keys its buffers through buffer_key");
        }
    }
}
#[cfg(test)]
#[path="map_streaming_gpu_idle_tests.rs"]
mod idle_tests;

/// Background factory-only snapshot. No admission, frame or draw is granted.
pub struct UploadedHandles {
    lease:Lease,
    resources:Vec<(Key,Raw)>,
    pub(crate) identity:QueueIdentity,
}
impl UploadedHandles {
    pub fn check(&self,source:&RendererPrepared)->Result<()> {
        source.check()?;self.check_token_association(|t|t.is(source))
    }
    /// bank_template P3: the same check for a window that keeps only the payload-free token.
    pub fn check_token(&self,token:&PreparedToken)->Result<()> {
        token.check()?;self.check_token_association(|t|t.same(token))
    }
    fn check_token_association(&self,same:impl Fn(&PreparedToken)->bool)->Result<()> {
        let _call=self.lease.state.owner_epoch.enter().map_err(bad)?;
        self.lease.state.store.healthy()?;
        let i=self.lease.state.inner.lock().map_err(|_|bad("uploaded snapshot poisoned"))?;
        if !i.uploaded||i.error.is_some()||!same(&i.token){return Err(bad("uploaded source association changed"));}Ok(())
    }
    pub fn resources(&self)->impl Iterator<Item=(&Key,&Raw)> {self.resources.iter().map(|(k,r)|(k,r))}
}
impl Drop for UploadedHandles {
    fn drop(&mut self){let handles=std::mem::take(&mut self.resources);match self.lease.state.store.cleanup.lock(){Ok(mut q)=>q.push_back(Cleanup::DrawHandles(handles)),Err(_)=>std::mem::forget(handles)}}
}
impl UploadedWindow {
    /// 900: another lease on the same resident window (the store keeps the
    /// window's resources while any lease lives), for binders that create a
    /// window's domain GPU state off the frame thread.
    pub fn share(&self)->UploadedWindow{UploadedWindow{lease:Lease::new(self.lease.state.clone())}}
    /// Only use off the render thread while constructing an exact source factory.
    pub fn source_handles(&self,source:&RendererPrepared)->Result<UploadedHandles>{
        let _call=self.lease.state.owner_epoch.enter().map_err(bad)?;
        source.check()?;self.lease.state.store.healthy()?;
        let i=self.lease.state.inner.lock().map_err(|_|bad("uploaded window poisoned"))?;
        if !i.uploaded||i.error.is_some()||!i.token.is(source){return Err(bad("foreign or incomplete genuine source upload"));}
        let mut resources=Vec::with_capacity(i.assets.len());
        for a in &i.assets {if !a.ready.load(Ordering::Acquire)||a.cancelled.load(Ordering::Acquire){return Err(bad("incomplete or cancelled source allocation"));}let raw=a.raw.lock().map_err(|_|bad("actual source resource poisoned"))?;resources.push((a.key.clone(),raw.as_ref().ok_or_else(||bad("source allocation retired"))?.clone()));}
        Ok(UploadedHandles{lease:Lease::new(self.lease.state.clone()),identity:self.lease.state.store.identity,resources})
    }
}

/// Genuine same-device cleanup/identity custody for the source draw adapter.
pub(crate) struct GpuCustodian{owner_epoch:UploadOwner,store:Arc<Store>}
impl GpuCustodian{
    pub(crate) fn identity(&self)->QueueIdentity{self.store.identity}
    pub fn check(&self)->Result<()>{self.store.healthy()}
    pub(crate) fn same_upload(&self,h:&UploadedHandles)->bool{self.owner_epoch.same(&h.lease.state.owner_epoch) && Arc::ptr_eq(&self.store,&h.lease.state.store)}
    pub(crate) fn defer_views(&self,views:Vec<wgpu::TextureView>){match self.store.cleanup.lock(){Ok(mut q)=>q.push_back(Cleanup::FrameViews(views,self.store.clone())),Err(_)=>std::mem::forget(views)}}
}
impl UploadQueue{pub(crate) fn draw_custodian(&self)->GpuCustodian{GpuCustodian{owner_epoch:self.owner_epoch.clone(),store:self.store.clone()}}}
