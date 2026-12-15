import test from 'node:test';
import assert from 'node:assert/strict';
import { parseSinks, listOutputs } from '../audio-outputs.mjs';

const sink = (name, description, props) => ({ name, description, properties: props });

test('wired outputs of one card get one key each, stable across profiles', () => {
    const card = 'alsa_card.pci-0000_00_1f.3-platform-skl_hda_dsp_generic';
    const out = parseSinks([
        sink('alsa_output.pci-x.HiFi__HDMI1__sink', 'HDMI 1', { 'device.name': card }),
        sink('alsa_output.pci-x.HiFi__Speaker__sink', 'Speaker', { 'device.name': card }),
    ], 'alsa_output.pci-x.HiFi__Speaker__sink');
    assert.equal(new Set(out.map(o => o.key)).size, 2);
    assert.match(out[1].key, /#HiFi__Speaker__sink$/);
    assert.equal(out[1].isDefault, true);
    assert.equal(out[0].bluetooth, false);
});

test('a lone device is keyed by its device name or serial, Bluetooth by address whatever the profile', () => {
    const a2dp = parseSinks([sink('bluez_output.AA_BB_CC_DD_EE_FF.1', 'Buds', { 'api.bluez5.address': 'AA:BB:CC:DD:EE:FF' })], '')[0];
    const hsp = parseSinks([sink('bluez_output.AA_BB_CC_DD_EE_FF.2', 'Buds', { 'api.bluez5.address': 'AA:BB:CC:DD:EE:FF' })], '')[0];
    assert.equal(a2dp.key, 'bt:AA:BB:CC:DD:EE:FF');
    assert.equal(a2dp.key, hsp.key, 'a profile change keeps the key');
    assert.equal(a2dp.bluetooth, true);
    assert.equal(parseSinks([sink('s', 'USB DAC', { 'device.serial': 'SN123', 'device.name': 'alsa_card.usb' })], '')[0].key, 'dev:SN123');
    assert.equal(parseSinks([sink('alsa_output.only', 'Only', { 'device.name': 'alsa_card.only' })], '')[0].key, 'dev:alsa_card.only');
    assert.equal(parseSinks([sink('weird', 'W', {})], '')[0].key, 'node:weird');
});

test('other platforms report no outputs', async () => {
    assert.deepEqual(await listOutputs('win32'), []);
});
