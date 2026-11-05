import trimesh, numpy as np, glob, os, itertools
d='/home/rpw/.hermes/cache/scratch/mb/step_ee/'; O=np.array([0,-275.85,158.7])
ee=trimesh.load('/mnt/e/Downloads/dobot_stl/end_effector_mount.stl')
br=trimesh.load(d+'2100001_1.stl'); print('step bracket ext',np.round(br.extents,2), 'our',np.round(ee.extents,2))
best=None
for R in itertools.product([0,90,180,270],repeat=3):
    M=trimesh.transformations.euler_matrix(*np.radians(R),'sxyz')
    b=br.copy(); b.apply_transform(M)
    if np.abs(b.extents[:2]-ee.extents[:2]).max()>3: continue
    M=trimesh.transformations.translation_matrix(ee.bounds.mean(0)-b.bounds.mean(0))@M
    Ti,_,c=trimesh.registration.icp(br.sample(3000),ee,initial=M,max_iterations=40)
    if best is None or c<best[1]: best=(Ti,c,R)
Ti,c,R=best; print('best init rot',R,'icp cost',round(c,3))
b=br.copy(); b.apply_transform(Ti); dd=trimesh.proximity.signed_distance(ee,b.sample(4000)); print('bracket |d| median %.2f p95 %.2f'%(np.median(abs(dd)),np.percentile(abs(dd),95)))
np.save('/home/rpw/.hermes/cache/scratch/mb/T_step2stl.npy',Ti)
for f in sorted(glob.glob(d+'*.stl')):
    m=trimesh.load(f); m.apply_transform(Ti); m.apply_translation(-O); print(os.path.basename(f),np.round(m.bounds,1).tolist())
    m.export('/home/rpw/.hermes/cache/scratch/mb/step_ee/tf_'+os.path.basename(f))
