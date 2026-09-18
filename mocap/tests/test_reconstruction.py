"""Known stereo geometry exercises the current reconstruction API."""
import numpy as np
from irtracking.params import ExtrinsicParams, IntrinsicParams
from irtracking.world import triangulate_correspondences


def test_known_stereo_depth_and_single_view_rejection():
    k = np.array([[500., 0., 320.], [0., 500., 240.], [0., 0., 1.]])
    intrinsics = {i: IntrinsicParams(k, np.zeros(5)) for i in (0, 1)}
    extrinsics = {
        0: ExtrinsicParams(t=np.zeros(3), R=np.eye(3)),
        1: ExtrinsicParams(t=np.array([-100., 0., 0.]), R=np.eye(3)),
    }
    # A point 1000 mm in front has a 50 px disparity for a 100 mm baseline.
    corr = [np.array([320., 240.]), np.array([270., 240.])]
    points = triangulate_correspondences([corr], intrinsics, extrinsics, 0.01)
    assert len(points) == 1
    np.testing.assert_allclose([points[0].x, points[0].y, points[0].z], [0., 0., 1000.], atol=0.01)
    assert triangulate_correspondences([[corr[0], None]], intrinsics, extrinsics) == []
