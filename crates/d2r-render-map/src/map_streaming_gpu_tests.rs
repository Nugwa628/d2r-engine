//! CPU-only proof of planning, transport layout, reservations and custody.
//! No adapter/device/queue/Noop backend is instantiated by these tests.
use super::*;
use std::time::Instant;
fn limits()->Limits{
    Limits{
        destination_bytes:96,staging_bytes:1024,resources:3,windows:4,chunk_bytes:512,batch_copies:4,copy_estimate_ns:1000
    }
}
#[test]
fn retained_app_ledger_survives_different_scene_caps() {
    let stage = limits();
    assert_eq!(RetainedStore::default().limits_for_host(stage).unwrap(), stage);

    let larger_world = Limits { resources: 12, windows: 8, ..stage };
    let smaller_world = Limits { resources: 2, windows: 2, ..stage };
    assert_eq!(stage.for_retained_app(larger_world).unwrap(), stage);
    assert_eq!(stage.for_retained_app(smaller_world).unwrap(), stage);

    assert!(stage.for_retained_app(Limits { batch_copies: 2, ..larger_world }).is_err());
    assert!(stage.for_retained_app(Limits { windows: 0, ..smaller_world }).is_err());
}

#[test]
fn an_upload_cut_off_by_its_closing_world_is_no_failure() {
    let end = |close: bool, clients: usize, source_live: bool| {
        let host = crate::host_jobs::TestScope::begin();
        let owner = crate::host_jobs::uploads();
        if close { host.scope().seal(); }
        record_upload_error(&owner, &AtomicUsize::new(clients), source_live, || "upload window 7: source ticket".into());
        host.scope().seal();
        host.scope().uploads_after_poll(|| Ok(()))
    };
    assert!(end(false, 1, true).unwrap_err().contains("upload window 7"), "a real error stays fatal");
    assert_eq!(end(true, 1, true), Ok(()), "the world is closing");
    assert_eq!(end(false, 0, true), Ok(()), "nobody waits for the window");
    assert_eq!(end(false, 1, false), Ok(()), "the source was withdrawn");
}

fn descriptor(format:src::TextureFormat)->src::TextureDescriptor{
    src::TextureDescriptor{
        kind:3,width:7,height:5,layers:6,mips:3,source_format:77,format,dimension:src::ResourceDimension::Texture2d,view:src::TextureView::Cube,sample_count:1,sample_quality:0,resource_flags:0,most_detailed_mip:0,first_array_slice:0,array_size:Some(6),plane_slice:0,min_lod_clamp_bits:0
    }
}
#[test]
fn original_bc_cube_tail_and_layer_footprints(){
    let d=descriptor(src::TextureFormat::Bc3Unorm);
    let rows=texture_layout(d).unwrap();
    assert_eq!(rows.len(),18);
    assert_eq!(rows.iter().map(|r|r.bytes).sum::<u64>(),576);
    for layer in 0..6{
        let r=&rows[layer*3..layer*3+3];
        assert_eq!((r[0].width,r[0].height,r[0].row_bytes,r[0].pitch),(8,8,32,256));
        assert_eq!((r[1].width,r[1].height,r[1].bytes),(4,4,16));
        assert_eq!((r[2].width,r[2].height,r[2].bytes),(4,4,16));
        assert!(r.iter().all(|r|r.layer==layer as u32));
    }
    assert_eq!((d.width,d.height,d.mips),(7,5,3));
}
#[test]
fn original_volume_mips_preserve_all_slices(){
    let mut d=descriptor(src::TextureFormat::Rgba8Unorm);
    d.width=4;
    d.height=4;
    d.layers=4;
    d.dimension=src::ResourceDimension::Texture3d;
    d.view=src::TextureView::Texture3d;
    d.array_size=None;
    let rows=texture_layout(d).unwrap();
    assert_eq!(rows.len(),7);
    assert_eq!(rows.iter().map(|r|r.bytes).sum::<u64>(),292);
    assert_eq!(rows.iter().filter(|r|r.mip==1).map(|r|r.slice).collect::<Vec<_>>(),vec![0,1]);
    assert_eq!(rows.last().unwrap().bytes,4);
}
#[test]
fn unknown_or_excessive_source_shapes_refuse(){
    let d=descriptor(src::TextureFormat::Bc3Srgb);
    let mut bad=d;
    bad.sample_count=2;
    assert!(texture_layout(bad).is_err());
    bad=d;
    bad.resource_flags=1;
    assert!(texture_layout(bad).is_err());
    bad=d;
    bad.first_array_slice=1;
    assert!(texture_layout(bad).is_err());
    bad=d;
    bad.width=u32::MAX;
    assert!(texture_layout(bad).is_err());
    bad=d;
    bad.layers=u32::MAX;
    assert!(texture_layout(bad).is_err());
    bad=d;
    bad.mips=0;
    assert!(texture_layout(bad).is_err());
}
#[test]
fn simultaneous_constructors_cannot_oversubscribe_pending_reservations(){
    let l=Arc::new(Ledger{
        limits:limits(),state:Mutex::new(Accounting::default())
    }
    );
    let barrier=Arc::new(std::sync::Barrier::new(9));
    let(tx,rx)=std::sync::mpsc::channel();
    let mut threads=Vec::new();
    for _ in 0..8{
        let l=l.clone();
        let b=barrier.clone();
        let tx=tx.clone();
        threads.push(thread::spawn(move||{
            let charge=l.reserve(32,false);
            tx.send(charge.is_ok()).unwrap();
            b.wait();
            drop(charge);
        }
        ));
    }
    assert_eq!((0..8).filter(|_|rx.recv().unwrap()).count(),3);
    assert_eq!(l.state.lock().unwrap().destination_reserved,96);
    assert_eq!(l.state.lock().unwrap().destination_entries,3);
    barrier.wait();
    for t in threads{
        t.join().unwrap();
    }
    assert_eq!(l.state.lock().unwrap().destination_reserved,0);
}
#[test]
fn shared_owner_retains_charge_and_temporary_transport_counts(){
    let l=Arc::new(Ledger{
        limits:limits(),state:Mutex::new(Accounting::default())
    }
    );
    let owner=Arc::new(l.reserve(32,false).unwrap());
    let borrower=owner.clone();
    drop(owner);
    assert_eq!(l.state.lock().unwrap().destination_reserved,32);
    drop(borrower);
    assert_eq!(l.state.lock().unwrap().destination_reserved,0);
    let staged=l.reserve(1024,true).unwrap();
    assert!(l.reserve(1,true).is_err());
    assert_eq!(l.state.lock().unwrap().peak_staging,1024);
    drop(staged);
    assert_eq!(l.state.lock().unwrap().staging_reserved,0);
}
#[test]
fn unknown_submit_never_implies_drain_or_releases_charge(){
    let l=Arc::new(Ledger{
        limits:limits(),state:Mutex::new(Accounting::default())
    }
    );
    let charge=l.reserve(32,false).unwrap();
    let completion=Completion::default();
    completion.enter_submit();
    completion.fail_unsubmitted();
    assert!(!completion.drained());
    completion.returned();
    completion.fail_unsubmitted();
    assert!(!completion.drained());
    assert_eq!(l.state.lock().unwrap().destination_reserved,32);
    completion.callback();
    assert!(completion.drained());
    drop(charge);
    assert_eq!(l.state.lock().unwrap().destination_reserved,0);
    let unsubmitted=Completion::default();
    unsubmitted.fail_unsubmitted();
    assert!(unsubmitted.drained());
}
#[test]
fn one_actual_clock_and_byte_budget_across_windows(){
    let mut budget=UploadBudget::new(Instant::now(),Duration::from_millis(15),1024,512).unwrap();
    assert!(budget.try_chunk(512,Duration::from_nanos(1)));
    assert!(budget.try_chunk(512,Duration::from_nanos(1)));
    assert!(!budget.try_chunk(1,Duration::from_nanos(1)));
    let mut expired=UploadBudget::new(Instant::now()-Duration::from_millis(20),Duration::from_millis(15),1024,512).unwrap();
    assert!(!expired.try_chunk(512,Duration::from_nanos(1)));
    assert_eq!(expired.charged_bytes(),0);
}
#[test]
fn immutable_buffer_sharing_never_confuses_roles_or_sizes(){
    assert_ne!(Key::Buffer([1;
    32],BufferRole::Vertex,28),Key::Buffer([1;
    32],BufferRole::Index,28));
    assert_ne!(Key::Buffer([1;
    32],BufferRole::Vertex,28),Key::Buffer([1;
    32],BufferRole::Vertex,32));
    assert_ne!(Key::Buffer([1;
    32],BufferRole::Vertex,28),Key::Buffer([2;
    32],BufferRole::Vertex,28));
}
#[test]
#[ignore="explicit retained original owner and fresh output required; CPU only"]
fn actual_original_packets_build_complete_bounded_upload_plan()->std::result::Result<(),Box<dyn std::error::Error>>{
    use d2r_map::{
        authority::*,cache,encoded::{
            LocalResolver,Reference,VerifiedWorld,WindowValidator
        }
        ,streaming::Priority
    }
    ;
    use serde_json::{
        Value,json
    }
    ;
    use sha2::{
        Digest,Sha256
    }
    ;
    use std::path::{
        Path,PathBuf
    }
    ;
    fn read(p:impl AsRef<Path>)->std::result::Result<Value,Box<dyn std::error::Error>>{
        Ok(serde_json::from_slice(&std::fs::read(p)?)?)
    }
    fn fresh(p:&Path,v:&Value)->std::result::Result<(),Box<dyn std::error::Error>>{
        use std::io::Write;
        std::fs::create_dir_all(p.parent().unwrap())?;
        let mut f=std::fs::OpenOptions::new().write(true).create_new(true).open(p)?;
        f.write_all(&serde_json::to_vec(v)?)?;
        Ok(())
    }
    fn reference(p:&Path)->std::result::Result<Value,Box<dyn std::error::Error>>{
        let b=std::fs::read(p)?;
        Ok(json!({
            "path":p.canonicalize()?,"bytes":b.len(),"sha256":format!("{:x}",Sha256::digest(&b))
        }
        ))
    }
    let input=PathBuf::from(std::env::var_os("D2R_MAP_STREAMING_GPU_OWNER").ok_or("D2R_MAP_STREAMING_GPU_OWNER")?);
    let output=PathBuf::from(std::env::var_os("D2R_MAP_STREAMING_GPU_OUTPUT").ok_or("D2R_MAP_STREAMING_GPU_OUTPUT")?);
    assert!(!output.exists());
    std::fs::create_dir_all(&output)?;
    let started=Instant::now();
    println!("832PHASE original-start");
    let owner=read(&input)?;
    let mut active=owner["active"].clone();
    let base=read(active["runtimeStorage"]["manifest"]["path"].as_str().unwrap())?;
    let manifest=output.join("active/stream-manifest50.json");
    fresh(&manifest,&base)?;
    let mut transaction=read(active["runtimeStorage"]["transaction"]["path"].as_str().unwrap())?;
    active["runtimeStorage"]["manifest"]=reference(&manifest)?;
    transaction["files"]["manifest"]=active["runtimeStorage"]["manifest"].clone();
    let txn=output.join("active/transaction50.json");
    fresh(&txn,&transaction)?;
    active["runtimeStorage"]["transaction"]=reference(&txn)?;
    let mut resolver=LocalResolver;
    let world=VerifiedWorld::load(&mut resolver,&active,&Reference::parse(&owner["originalCatalog"])?)?;
    let domain=Domain::new();
    let store=SnapshotStore::new(domain.clone())?;
    let authority=Arc::new(Authority::from_snapshots(domain.clone(),parse_sha(active["logical"]["assemblySHA256"].as_str().unwrap())?,world.facts())?);
    let store_root=PathBuf::from(base["windows"].as_object().unwrap().values().next().unwrap()["inputs"][0]["storeRoot"].as_str().unwrap());
    let validator=WindowValidator::new(authority.source(),store,store_root,PathBuf::from(owner["inputRoot"].as_str().unwrap()),world)?;
    let baseline=validator.pin_base(&mut resolver)?;
    println!("832PHASE genuine-base-validated {:?}",started.elapsed());
    let config=cache::Config{
        directory:output.clone(),active,active_revision:owner["activeRevision"].as_u64().unwrap(),world_seed:151
    }
    ;
    let mut driver=rt::Driver::start(authority.clone(),validator,baseline,config,LocalResolver,true,rt::Limits{
        windows:2,completed:2,total_row_bytes:1024*1024,source_fact_cache_bytes:8*1024*1024
    }
    )?;
    let key=base["windows"].as_object().unwrap().keys().next().unwrap().clone();
    driver.publish(1,vec![rt::RequestedWindow{
        key:key.clone(),row:base["windows"][&key].clone().into(),priority:Priority::Current
    }
    ])?;
    let handoff=loop{
        if let Some(e)=driver.poll()?{
            match e{
                rt::Event::Prepared(h)=>break h,rt::Event::Failed{
                    error,..
                }
                =>return Err(error.into()),_=>{
                }
            }
        }
        if started.elapsed()>Duration::from_secs(90){
            return Err("source preparation timeout".into());
        }
        thread::sleep(Duration::from_millis(1));
    }
    ;
    let inputs=handoff.inputs()?.clone();
    let bound=Limits{
        destination_bytes:4*1024*1024*1024,staging_bytes:64*1024*1024,resources:8192,windows:4,chunk_bytes:1024*1024,batch_copies:8,copy_estimate_ns:100_000
    }
    ;
    let plan=UploadPlan::build(inputs.clone(),bound)?;
    assert!(plan.shares_source(&inputs));
    assert_eq!(inputs.packet(0)?.profile(),src::Profile::SourceBank);
    assert!(!plan.bindings.is_empty());
    assert!(plan.resource_count()>1);
    assert!(plan.copies>=plan.resource_count());
    assert!(plan.resources.iter().flat_map(|r|&r.copies).all(|c|c.staging_bytes<=bound.chunk_bytes));
    assert!(plan.programs.iter().any(|p|p.source_program_sha256.is_none()),"missing Packet factory stays explicit HOLD");
    let actual_bindings=(0..2).map(|p|{
        let p=inputs.packet(p).unwrap();
        std::iter::once(p.terrain()).chain(p.models()).map(|m|m.bindings().len()).sum::<usize>()
    }
    ).sum::<usize>()+inputs.grass()?.inputs().len();
    assert_eq!(plan.bindings.len(),actual_bindings);
    assert!(plan.bindings.iter().all(|b|b.packet==2||b.header.is_some()));
    let alias_plan=UploadPlan::build(inputs.clone(),bound)?;
    assert_eq!(plan.resources.iter().map(|r|r.key.clone()).collect::<Vec<_>>(),alias_plan.resources.iter().map(|r|r.key.clone()).collect::<Vec<_>>());
    fresh(&output.join("PROOF.private.json"),&json!({
        "cpu_only":true,"gpu_executed":false,"resource_count":plan.resource_count(),"copies":plan.copies,"bindings":plan.bindings.len(),"destination_logical_bytes":plan.destination_bytes,"source_bundle_shared":true,"draw_qualified":false,"elapsed_seconds":started.elapsed().as_secs_f64()
    }
    ))?;
    driver.publish(2,vec![])?;
    assert!(plan.source.check().is_err());
    assert!(UploadPlan::build(inputs,bound).is_err());
    drop(alias_plan);
    drop(plan);
    drop(handoff);
    driver.shutdown()?;
    println!("832PHASE original-plan-pass {:?}",started.elapsed());
    Ok(())
}

#[test]
fn equal_numeric_labels_cannot_forge_device_domain_ownership(){let actual=Arc::new((1u64,1u64));let lease=actual.clone();let foreign=Arc::new((1u64,1u64));assert!(same_owner(&actual,&lease).is_ok());assert!(same_owner(&actual,&foreign).is_err());}

/// 900c: arena chunk free list: best fit, split, coalescing on return.
#[test]
fn arena_free_list_best_fit_and_coalescing(){
    let mut f=FreeList::new(4096);
    let a=f.take(0,4096,256);assert_eq!(a,0);
    let (o,l)=f.best(512).unwrap();let b=f.take(o,l,512);assert_eq!(b,256);
    let (o,l)=f.best(256).unwrap();let c=f.take(o,l,256);assert_eq!(c,768);
    assert_eq!(f.ranges(),vec![(1024,3072)]);
    f.give(b,512);
    assert_eq!(f.ranges(),vec![(256,512),(1024,3072)]);
    // best fit picks the smallest hole that holds the request
    assert_eq!(f.best(256),Some((256,512)));
    f.give(a,256);f.give(c,256);
    assert_eq!(f.ranges(),vec![(0,4096)]);
    assert_eq!(f.bytes(),4096);
    assert_eq!(f.best(8192),None);
}
#[test]
fn arrow_staging_pool_is_byte_bounded(){
    // viewer limits: 256 MiB staging ring, 4 MiB chunks -> the old pool held 64 buffers (252+ MiB idle)
    let l=Limits{staging_bytes:256<<20,chunk_bytes:4<<20,..limits()};
    assert_eq!(staging_pool_bound(&l,None),64<<20);
    assert_eq!(staging_pool_bound(&l,None)/l.chunk_bytes,16);
    assert_eq!(staging_pool_bound(&l,Some(256)),256<<20,"override restores the old pool");
    assert_eq!(staging_pool_bound(&l,Some(4096)),256<<20,"never above the staging ring");
    assert_eq!(staging_pool_bound(&l,Some(0)),4<<20,"at least one chunk");
}

/// The arena prewarm copies at most the cap; 0 = uncapped (the caller's count).
#[test]
fn arenacap_prewarm_copies_capped() {
    assert_eq!(prewarm_copies(30, 8), 8);
    assert_eq!(prewarm_copies(4, 8), 4);
    assert_eq!(prewarm_copies(30, 0), 30);
}

/// Bytes already re-mapping count against the idle pool bound (empty pool here, so
/// no device is needed): four 21 MiB ring-mip buffers drained together fit a 64 MiB pool only while
/// the earlier ones are counted.
#[test]
fn stagepend_pending_counts_against_the_pool_bound(){
    let (cap,size)=(64u64<<20,21u64<<20);
    let mut pending=0;
    let mut remapped=0;
    for _ in 0..4{
        if staging_fits_pending(&[],pending,size,cap){pending+=size;remapped+=1;}
    }
    assert_eq!(remapped,3,"the 4th buffer is freed, not re-mapped");
    assert!(staging_fits_pending(&[],0,size,cap)&&!staging_fits_pending(&[],cap,1,cap));
}

/// Staging buffers are copy-sized power-of-two classes (>= STAGING_CLASS_MIN), or chunk-sized when off.
#[test]
fn staging_buffer_size_classes(){
    let chunk=4u64<<20;
    assert_eq!(staging_buffer_size(1,chunk,true),STAGING_CLASS_MIN);
    assert_eq!(staging_buffer_size(126_000,chunk,true),128<<10);
    assert_eq!(staging_buffer_size(128<<10,chunk,true),128<<10);
    assert_eq!(staging_buffer_size(5<<20,chunk,true),8<<20);
    assert_eq!(staging_buffer_size(126_000,chunk,false),chunk);
    assert_eq!(staging_buffer_size(5<<20,chunk,false),5<<20);
    for n in [1u64,4,1000,65_537,3<<20]{let s=staging_buffer_size(n,chunk,true);assert!(s>=n&&s%4==0&&s.is_power_of_two());}
}

#[test]
fn endless_pending_rounds_pass_over_uploaded_windows(){
    // Former rule: 8 popped jobs per round, uploaded or not.
    assert_eq!(round_visits(false,16),ROUND_STEPS);
    assert!(counts_toward_round(false,false));
    // Hybrid rule: every queued window may be visited; only uploads that stepped use a round step.
    assert_eq!(round_visits(true,16),16);
    assert_eq!(round_visits(true,3),3);
    assert!(!counts_toward_round(false,true));
    assert!(counts_toward_round(true,true));
    // 13 leased uploaded windows and 3 uploads: one round steps all 3 uploads.
    let queue=[false,false,false,false,false,true,false,false,false,false,true,false,false,false,false,true];
    let mut stepped=0;
    for &ran in queue.iter().take(round_visits(true,queue.len())){if stepped==ROUND_STEPS{break;}if counts_toward_round(ran,true){stepped+=1;}}
    assert_eq!(stepped,3);
    let mut former=0;
    for &ran in queue.iter().take(round_visits(false,queue.len())){if ran{former+=1;}}
    assert_eq!(former,1);
}

#[test]
fn upload_no_hol_gate_and_progress() {
    assert_eq!(UPLOAD_NO_HOL_ENV, "D2R_UPLOAD_NO_HOL");
    assert!(upload_no_hol_on());
    assert!(step_progressed("shared deferred"));
    assert!(step_progressed("shared ready"));
    assert!(!step_progressed("shared not ready (waits on owner)"));
    assert!(!step_progressed("all queued, awaiting ready"));
}
