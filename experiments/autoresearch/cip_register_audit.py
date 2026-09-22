"""Exact four-field readback audit; no device I/O or threshold estimation."""
FIELDS = ('0x5302', '0x5306', '0x530b', '0x5308')


def fields(snapshot):
    if not isinstance(snapshot, dict):
        raise ValueError('Missing CIP register snapshot')
    values = snapshot.get('registers')
    if not isinstance(values, dict):
        raise ValueError('Missing CIP register map')
    result = {}
    for key in FIELDS:
        value = values.get(key)
        if type(value) is not int or not 0 <= value <= 255:
            raise ValueError('Missing or invalid CIP byte: ' + key)
        result[key] = value
    return result


def expected_manual(before, acknowledgment):
    original = fields(before)
    if original['0x5308'] & 0x50:
        raise ValueError('CIP baseline is already manual')
    expected = {}
    for address, name in zip(FIELDS[:3], ('edge', 'denoise', 'sharpen')):
        value = acknowledgment.get(name)
        # This consumes the strictly validated ACK's decimal-string fields.
        if not isinstance(value, str) or not value.isascii() or not value.isdecimal():
            raise ValueError('Invalid acknowledged CIP threshold: ' + name)
        number = int(value)
        if not 0 <= number <= 255:
            raise ValueError('Out-of-range CIP threshold: ' + name)
        expected[address] = number
    expected['0x5308'] = original['0x5308'] | 0x50
    return expected


def verify(snapshot, expected):
    actual = fields(snapshot)
    if set(expected) != set(FIELDS):
        raise ValueError('Incomplete expected CIP state')
    differences = {key: {'expected': expected[key], 'actual': actual[key]}
                   for key in FIELDS if actual[key] != expected[key]}
    if differences:
        raise ValueError('CIP register readback mismatch: ' + repr(differences))
    return actual
