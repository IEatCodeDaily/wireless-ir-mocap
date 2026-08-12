from scripts.run_sensor_mode_pareto import SENSOR_FAMILIES, camera_compositions


def test_documented_sensor_mode_composition_counts():
    assert len(camera_compositions(tuple(SENSOR_FAMILIES["ov5640"]["profiles"]))) == 15
    assert len(camera_compositions(tuple(SENSOR_FAMILIES["ov9281"]["profiles"]))) == 5


def test_published_mode_tables_are_encoded_without_old_conservative_rates():
    ov5640 = SENSOR_FAMILIES["ov5640"]["profiles"]
    assert (ov5640["hd"].width, ov5640["hd"].height, ov5640["hd"].fps) == (1280, 720, 60.0)
    assert (ov5640["vga"].width, ov5640["vga"].height, ov5640["vga"].fps) == (640, 480, 90.0)
    assert (ov5640["qvga"].width, ov5640["qvga"].height, ov5640["qvga"].fps) == (320, 240, 120.0)


def test_ov9281_profiles_use_only_published_global_shutter_modes():
    ov9281 = SENSOR_FAMILIES["ov9281"]["profiles"]
    assert SENSOR_FAMILIES["ov9281"]["shutter"] == "global"
    assert (ov9281["1mp"].width, ov9281["1mp"].height, ov9281["1mp"].fps) == (1280, 800, 120.0)
    assert (ov9281["vga"].width, ov9281["vga"].height, ov9281["vga"].fps) == (640, 480, 180.0)
