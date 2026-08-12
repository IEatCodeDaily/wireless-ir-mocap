from scripts.run_mixed_sensor_cost_benefit import combined_profiles, endpoint_fraction


def test_combined_profiles_keep_sensor_modes_distinct():
    profiles = combined_profiles()
    assert (profiles["ov5640_hd"].width, profiles["ov5640_hd"].fps) == (1280, 60.0)
    assert (profiles["ov9281_1mp"].width, profiles["ov9281_1mp"].fps) == (1280, 120.0)
    assert (profiles["ov9281_vga"].width, profiles["ov9281_vga"].fps) == (640, 180.0)


def test_endpoint_fraction_measures_position_between_endpoints():
    assert endpoint_fraction(100.0, 150.0, 200.0) == 0.5
    assert endpoint_fraction(2.0, 1.5, 1.0) == 0.5
