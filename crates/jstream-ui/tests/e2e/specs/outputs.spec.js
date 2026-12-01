// The Outputs panel and the header: adding outputs through the settings dialog, the
// write-only stream key, start and stop on each row, Start all and a running row's stats
// line, Go Live and Record in the header, the encoder profile, the audio bus and the
// video mix applied on Save, editing encoder profiles and video mixes in their
// list-and-editor dialog and from an output's Edit encoder… and Edit mix…, Duplicate, an
// open dialog following another client, and deleting after a confirmation, through a
// real browser and the WebSocket API.
import {
  test, expect, connect, showPanel, outputRow, addOutput, openOutputSettings, openEncoders,
  statsTicks,
} from '../fixtures.js';

/** Connects and opens the inspector's Outputs page. */
async function openOutputs(page, daemon) {
  await connect(page, daemon);
  await showPanel(page, 'Outputs');
}

/** Deletes output `id` through its ⋯ menu and the confirmation. */
async function deleteOutput(page, id) {
  await outputRow(page, id).getByRole('button', { name: `More for ${id}` }).click();
  await page.getByRole('menuitem', { name: 'Delete…' }).click();
  const confirm = page.getByRole('dialog', { name: 'Delete output' });
  await expect(confirm).toContainText(`Delete ${id}?`);
  await confirm.getByRole('button', { name: 'Delete', exact: true }).click();
  await expect(confirm).toHaveCount(0);
}

test('the panel is a compact list: health in the header, then the program and each output on one row', async ({ page, daemon }) => {
  await openOutputs(page, daemon);
  const panel = page.locator('section.outputs');
  await expect(panel.locator('.outputs-head .health')).toHaveText('No stats yet');
  const rows = page.getByRole('list', { name: 'Outputs' }).getByRole('listitem');
  await expect(rows).toHaveCount(1);
  // Nothing to fill in until asked: no form, and no library under the rows.
  await expect(panel.getByRole('textbox')).toHaveCount(0);
  await expect(panel.getByRole('region', { name: 'Encoders' })).toHaveCount(0);

  await addOutput(page, 'rtmp', 'rtmp://live.example.com/app');
  await expect(rows).toHaveCount(2);
  const stream = outputRow(page, 'output-1');
  await expect(stream.locator('.output-row-target')).toContainText('live.example.com · Engine default');
  await expect(stream.locator('.output-row-main')).toHaveAttribute('title', 'Stream to rtmp://live.example.com/app');
  // Plain rtmp:// to another machine: a small warning, the full text on hover.
  await expect(stream.getByRole('img', { name: 'Stream key sent unencrypted' })).toHaveAttribute('title', /plain rtmp:\/\//);
  await expect(stream.locator('.output-row-note')).toHaveText('Set a stream key first.');

  // A double-click opens its settings, as Settings… does.
  await stream.locator('.output-row-name').dblclick();
  const dialog = page.getByRole('dialog', { name: 'Output settings' });
  await expect(dialog.locator('.modal-title')).toHaveText('Output settings');
  await expect(dialog.locator('.modal-sub')).toContainText('output-1 · ');
  await expect(dialog.getByRole('note')).toContainText('plain rtmp://');
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await expect(dialog).toHaveCount(0);
});

test('a stream goes live once its key is set, and the key is never shown', async ({ page, daemon }) => {
  await openOutputs(page, daemon);
  await addOutput(page, 'rtmp', 'rtmp://127.0.0.1/live');

  const stream = outputRow(page, 'output-1');
  await expect(stream.locator('.output-row-state')).toHaveText('Stopped');
  await expect(stream.locator('.output-row-main')).toHaveAttribute('title', 'Stream to rtmp://127.0.0.1/live');
  await expect(stream.getByRole('button', { name: 'Start' })).toBeDisabled();
  await expect(page.getByRole('button', { name: 'Go live' })).toBeDisabled();

  const key = 'live_e2e_9f3a7c21-secret';
  let dialog = await openOutputSettings(page, 'output-1');
  await dialog.getByLabel('Stream key').fill(`${key}\n`);
  await dialog.getByRole('button', { name: 'Save' }).click();
  await expect(dialog).toHaveCount(0);
  await expect(stream.locator('.output-row-note')).toHaveCount(0);
  expect(await page.content()).not.toContain(key);

  // A set key reads as Saved, with Replace… and Remove.
  dialog = await openOutputSettings(page, 'output-1');
  await expect(dialog.locator('.key-mask')).toHaveText('Saved');
  await expect(dialog.getByRole('button', { name: 'Replace…' })).toBeVisible();
  await expect(dialog.locator('input[type="password"]')).toHaveCount(0);
  await dialog.getByRole('button', { name: 'Cancel' }).click();

  await page.getByRole('button', { name: 'Go live' }).click();
  await expect(stream.locator('.output-row-state')).toHaveText('Live');
  await expect(stream).toHaveClass(/\blive\b/);
  dialog = await openOutputSettings(page, 'output-1');
  await expect(dialog.getByLabel('Server URL')).toBeDisabled();
  await expect(dialog.getByRole('button', { name: 'Delete…' })).toBeDisabled();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await stream.getByRole('button', { name: 'More for output-1' }).click();
  await expect(page.getByRole('menuitem', { name: 'Delete…' })).toBeDisabled();
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'End stream' }).click();
  await expect(stream.locator('.output-row-state')).toHaveText('Stopped');

  // Remove applies on Save, like every other field.
  dialog = await openOutputSettings(page, 'output-1');
  await dialog.getByRole('button', { name: 'Remove' }).click();
  await expect(dialog.locator('.key-mask')).toHaveText('Removed on Save');
  await dialog.getByRole('button', { name: 'Save' }).click();
  await expect(dialog).toHaveCount(0);
  await expect(stream.locator('.output-row-note')).toHaveText('Set a stream key first.');

  // Delete asks first; Cancel keeps it.
  await stream.getByRole('button', { name: 'More for output-1' }).click();
  await page.getByRole('menuitem', { name: 'Delete…' }).click();
  await page.getByRole('dialog', { name: 'Delete output' }).getByRole('button', { name: 'Cancel' }).click();
  await expect(stream).toHaveCount(1);
  await deleteOutput(page, 'output-1');
  await expect(stream).toHaveCount(0);
});

test('a stream added with its key can start at once', async ({ page, daemon }) => {
  await openOutputs(page, daemon);
  await page.getByRole('button', { name: '+ Add output' }).click();
  const dialog = page.getByRole('dialog', { name: 'Output settings' });
  // Its name starts as the first ID free, in a field (C16), and Settings shows it.
  await expect(dialog.getByRole('textbox', { name: 'Name' })).toHaveValue('output-1');
  await expect(dialog.getByRole('group', { name: 'Kind' }).getByRole('button', { name: 'Stream' })).toHaveAttribute('aria-pressed', 'true');
  await expect(dialog.getByRole('button', { name: 'Add', exact: true })).toBeDisabled();
  await dialog.getByLabel('Server URL').fill('rtmps://127.0.0.1/app');
  await dialog.getByLabel('Stream key').fill('live_e2e_added-with-key');
  await dialog.getByRole('button', { name: 'Add', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  const stream = outputRow(page, 'output-1');
  await expect(stream.getByRole('button', { name: 'Start' })).toBeEnabled();
  await expect(page.getByRole('button', { name: 'Go live' })).toBeEnabled();
  expect(await page.content()).not.toContain('live_e2e_added-with-key');
});

test('a recording starts and stops on its own row', async ({ page, daemon }) => {
  await openOutputs(page, daemon);
  await addOutput(page, 'record', '/tmp/shows');

  const recording = outputRow(page, 'output-1');
  await expect(recording.locator('.output-row-target')).toContainText("shows · Last recording's");
  await expect(recording.locator('.output-row-main')).toHaveAttribute('title', 'Record into /tmp/shows');
  const dialog = await openOutputSettings(page, 'output-1');
  await expect(dialog.getByLabel('Stream key')).toHaveCount(0);
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  // "Go live" is for streams only.
  await expect(page.getByRole('button', { name: 'Go live' })).toBeDisabled();
  await recording.getByRole('button', { name: 'Start' }).click();
  await expect(recording.locator('.output-row-state')).toHaveText('Live');
  await recording.getByRole('button', { name: 'Stop' }).click();
  await expect(recording.locator('.output-row-state')).toHaveText('Stopped');

  // The header's Record starts every recording, and stops them while they run.
  const header = page.locator('header.app-header');
  await header.getByRole('button', { name: 'Record', exact: true }).click();
  await expect(recording.locator('.output-row-state')).toHaveText('Live');
  await header.getByRole('button', { name: 'Stop recording' }).click();
  await expect(recording.locator('.output-row-state')).toHaveText('Stopped');
});

test('a server URL edit and an encoder choice reach the engine on OK, and Cancel sends nothing', async ({ page, daemon }) => {
  await openOutputs(page, daemon);
  await addOutput(page, 'rtmp', 'rtmp://127.0.0.1/live');
  const stream = outputRow(page, 'output-1');

  let dialog = await openOutputSettings(page, 'output-1');
  await dialog.getByLabel('Server URL').fill('rtmps://127.0.0.1/discarded');
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await expect(stream.locator('.output-row-main')).toHaveAttribute('title', 'Stream to rtmp://127.0.0.1/live');

  dialog = await openOutputSettings(page, 'output-1');
  await dialog.getByLabel('Server URL').fill('rtmps://127.0.0.1/app');
  await dialog.getByLabel('Encoder', { exact: true }).selectOption({ label: 'High quality' });
  // Save sends both and closes; there is no Apply (C16).
  await expect(dialog.getByRole('button', { name: 'Apply' })).toHaveCount(0);
  await dialog.getByRole('button', { name: 'Save' }).click();
  await expect(dialog).toHaveCount(0);
  await expect(stream.locator('.output-row-main')).toHaveAttribute('title', 'Stream to rtmps://127.0.0.1/app');
  await expect(stream.locator('.output-row-target')).toContainText('127.0.0.1 · High quality');

  // A fresh page reads both back from the engine.
  await openOutputs(page, daemon);
  await expect(stream.locator('.output-row-main')).toHaveAttribute('title', 'Stream to rtmps://127.0.0.1/app');
  dialog = await openOutputSettings(page, 'output-1');
  await expect(dialog.getByLabel('Encoder', { exact: true })).toHaveValue('hq');
});

test('an output carries the bus its Audio select picks', async ({ page, daemon }) => {
  await connect(page, daemon);
  await showPanel(page, 'Audio mixer');
  const buses = page.locator('.mixer-panel .fold');
  await buses.locator('.fold-toggle').click();
  await buses.getByRole('textbox', { name: 'New bus name' }).fill('Stream');
  await buses.getByRole('button', { name: 'Add bus' }).click();
  await expect(buses.locator('.strip .strip-name')).toHaveText(['Master', 'Stream']);

  await showPanel(page, 'Outputs');
  await addOutput(page, 'record', '/tmp/a');
  let dialog = await openOutputSettings(page, 'output-1');
  const audio = dialog.getByLabel('Bus');
  await expect(audio.locator('option:checked')).toHaveText('Master');
  await audio.selectOption({ label: 'Stream' });
  await dialog.getByRole('button', { name: 'Save' }).click();
  await expect(dialog).toHaveCount(0);
  // A fresh page reads it back from the engine.
  await openOutputs(page, daemon);
  dialog = await openOutputSettings(page, 'output-1');
  await expect(dialog.getByLabel('Bus').locator('option:checked')).toHaveText('Stream');
});

test('an encoder profile and a vertical video mix are made, used and kept', async ({ page, daemon }) => {
  await openOutputs(page, daemon);
  await addOutput(page, 'record', '/tmp/archive');

  // A list on the left, the editor of the one picked on the right.
  let library = await openEncoders(page);
  const editor = () => library.locator('.library-editor');
  const encoders = () => library.getByRole('region', { name: 'Encoders' });
  const mixes = () => library.getByRole('region', { name: 'Video mixes' });
  await expect(editor()).toContainText('Pick an encoder or a video mix');
  await encoders().getByRole('button', { name: 'New encoder' }).click();
  const form = library.getByRole('form', { name: 'New encoder' });
  // A new profile is named for what it encodes, so a select reads it as a choice.
  await expect(form.getByLabel('Encoder name')).toHaveValue('Default H.264');
  await form.getByLabel('Encoder name').fill('AV1 archive');
  await form.getByLabel('Video codec').selectOption({ label: 'AV1' });
  await form.getByLabel('Rate control').selectOption('vbr');
  await form.getByLabel('Bit rate', { exact: true }).fill('6000');
  await form.getByLabel('Peak bit rate', { exact: true }).fill('5000');
  await form.getByRole('button', { name: 'Save' }).click();
  // The form names the field the engine would refuse, and stays open.
  await expect(form.getByRole('alert')).toContainText('Peak bit rate');
  await form.getByLabel('Peak bit rate', { exact: true }).fill('9000');
  await form.getByRole('button', { name: 'Save' }).click();
  // Saved, the editor moves to the new profile, which the list shows in a few words and
  // the editor in full.
  await expect(form).toHaveCount(0);
  const encoderForm = library.getByRole('form', { name: 'Edit encoder' });
  await expect(encoderForm.getByLabel('Encoder name')).toHaveValue('AV1 archive');
  await expect(encoderForm.locator('.profile-summary')).toHaveText(
    'AV1 · VBR 6000 kbps, peak 9000 · keyframe every 2 s · hardware first · AAC 160 kbps',
  );
  const archive = encoders().getByRole('button', { name: /AV1 archive/ });
  await expect(archive).toContainText('AV1 · 6000 kbps VBR · HW');
  await expect(archive).toHaveAttribute('aria-pressed', 'true');

  await mixes().getByRole('button', { name: 'New video mix' }).click();
  const mixForm = library.getByRole('form', { name: 'New video mix' });
  await expect(mixForm.getByLabel('Size')).toHaveValue('3');
  await mixForm.getByRole('button', { name: 'Save' }).click();
  const vertical = mixes().getByRole('button', { name: /Vertical/ });
  await expect(vertical).toContainText('1080 × 1920 · Program');
  await expect(library.getByRole('form', { name: 'Edit video mix' })).toBeVisible();
  await library.getByRole('button', { name: 'Close', exact: true }).last().click();
  await expect(library).toHaveCount(0);

  let dialog = await openOutputSettings(page, 'output-1');
  await dialog.getByLabel('Encoder', { exact: true }).selectOption({ label: 'AV1 archive' });
  await dialog.getByLabel('Shows').selectOption({ label: 'Vertical' });
  await dialog.getByRole('button', { name: 'Save' }).click();
  await expect(dialog).toHaveCount(0);
  await expect(outputRow(page, 'output-1').locator('.output-row-target')).toContainText('archive · AV1 archive');
  // In use, neither can be deleted.
  library = await openEncoders(page);
  await archive.click();
  await expect(library.getByRole('button', { name: 'Delete AV1 archive' })).toBeDisabled();
  await expect(library.getByRole('button', { name: 'Delete AV1 archive' })).toHaveAttribute('title', /Used by output-1/);
  await vertical.click();
  await expect(library.getByRole('button', { name: 'Delete Vertical' })).toBeDisabled();

  // A fresh page reads it all back from the engine, and an edit keeps the mix's ID.
  await openOutputs(page, daemon);
  dialog = await openOutputSettings(page, 'output-1');
  await expect(dialog.getByLabel('Encoder', { exact: true }).locator('option:checked')).toHaveText('AV1 archive');
  await expect(dialog.getByLabel('Shows').locator('option:checked')).toHaveText('Vertical');
  // Edit mix… opens the library over the settings, on that mix.
  await dialog.getByRole('button', { name: 'Edit mix…' }).click();
  library = page.getByRole('dialog', { name: 'Encoders & mixes' });
  const edit = library.getByRole('form', { name: 'Edit video mix' });
  await expect(edit.getByLabel('Video mix name')).toHaveValue('Vertical');
  await edit.getByLabel('Size').selectOption({ label: '720 × 1280 (vertical)' });
  await edit.getByRole('button', { name: 'Save' }).click();
  await expect(edit.getByRole('status')).toHaveText('Saved.');
  await expect(vertical).toContainText('720 × 1280 · Program');
  await library.getByRole('button', { name: 'Close', exact: true }).last().click();
  await expect(dialog.getByLabel('Shows').locator('option:checked')).toHaveText('Vertical');
  // Edit encoder… opens it on the output's encoder; the engine's default has none.
  await dialog.getByRole('button', { name: 'Edit encoder…' }).click();
  await expect(library.getByRole('form', { name: 'Edit encoder' }).getByLabel('Encoder name')).toHaveValue('AV1 archive');
  await library.getByRole('button', { name: 'Close', exact: true }).last().click();
  await dialog.getByLabel('Encoder', { exact: true }).selectOption({ label: 'Engine default' });
  // The engine's default has nothing to edit, so Edit… goes (C16).
  await expect(dialog.getByRole('button', { name: 'Edit encoder…' })).toHaveCount(0);
  await dialog.getByRole('button', { name: 'New encoder…' }).click();
  await expect(library.getByRole('form', { name: 'New encoder' })).toBeVisible();
  await library.getByRole('button', { name: 'Close', exact: true }).last().click();

  // Back on the program, the mix can go.
  await dialog.getByLabel('Shows').selectOption({ label: 'Program (canvas size)' });
  await expect(dialog.getByRole('button', { name: 'Edit mix…' })).toHaveCount(0);
  await dialog.getByRole('button', { name: 'Save' }).click();
  await expect(dialog).toHaveCount(0);
  library = await openEncoders(page);
  await vertical.click();
  await library.getByRole('button', { name: 'Delete Vertical' }).click();
  await expect(vertical).toHaveCount(0);
  await expect(editor()).toContainText('Pick an encoder or a video mix');
});

test('Start all starts every output that can start, Stop all stops what runs, and a running row shows its stats', async ({ page, daemon }) => {
  const send = await statsTicks(page);
  await openOutputs(page, daemon);
  const head = page.locator('.outputs-head');
  const all = head.getByRole('button', { name: 'Start all' });
  const stopAll = head.getByRole('button', { name: 'Stop all' });
  await expect(all).toBeDisabled();
  await expect(stopAll).toHaveCount(0);
  await addOutput(page, 'record', '/tmp/a');
  await addOutput(page, 'record', '/tmp/b');
  // A stream without its key can't start, so Start all leaves it.
  await addOutput(page, 'rtmp', 'rtmps://live.example.com/app');
  await expect(all).toBeEnabled();
  await all.click();
  await expect(outputRow(page, 'output-1').locator('.output-row-state')).toHaveText('Live');
  await expect(outputRow(page, 'output-2').locator('.output-row-state')).toHaveText('Live');
  await expect(outputRow(page, 'output-3').locator('.output-row-state')).toHaveText('Stopped');
  // Nothing left that can start; Stop all sits beside it while anything runs.
  await expect(all).toBeDisabled();
  await expect(stopAll).toBeVisible();

  send({
    seq: 1,
    drops: {},
    outputs: [{ output_id: 'output-1', uptime_ms: 754_000, kbps: 2_450, dropped_frames: 2, dropped_packets: 1 }],
  });
  await expect(outputRow(page, 'output-1').locator('.output-row-stats')).toHaveText('2.45 Mbps · 3 dropped · 00:12:34');
  await expect(outputRow(page, 'output-2').locator('.output-row-stats')).toHaveCount(0);

  await stopAll.click();
  await expect(outputRow(page, 'output-1').locator('.output-row-state')).toHaveText('Stopped');
  await expect(outputRow(page, 'output-2').locator('.output-row-state')).toHaveText('Stopped');
  // A stopped row has no stats line, even before the next tick.
  await expect(outputRow(page, 'output-1').locator('.output-row-stats')).toHaveCount(0);
  await expect(stopAll).toHaveCount(0);
  await expect(all).toBeEnabled();
});

test('Duplicate adds a copy without the stream key, a recording\'s into the same folder, and opens its settings', async ({ page, daemon }) => {
  await openOutputs(page, daemon);
  await addOutput(page, 'rtmp', 'rtmps://live.example.com/app');
  let dialog = await openOutputSettings(page, 'output-1');
  await dialog.getByRole('textbox', { name: 'Stream key' }).fill('abcd-1234');
  await dialog.getByRole('button', { name: 'Save' }).click();
  await expect(dialog).toHaveCount(0);
  await expect(outputRow(page, 'output-1').locator('.output-row-note')).toHaveCount(0);

  await outputRow(page, 'output-1').getByRole('button', { name: 'More for output-1' }).click();
  await page.getByRole('menuitem', { name: 'Duplicate' }).click();
  dialog = page.getByRole('dialog', { name: 'Output settings' });
  await expect(dialog.locator('.modal-title')).toHaveText('Output settings');
  await expect(dialog.locator('.modal-sub')).toContainText('output-2 · ');
  await expect(dialog.getByLabel('Server URL')).toHaveValue('rtmps://live.example.com/app');
  // The key never reaches the page, so the copy has none.
  await expect(dialog.getByRole('textbox', { name: 'Stream key' })).toHaveAttribute('placeholder', 'Paste the stream key');
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await expect(outputRow(page, 'output-2').locator('.output-row-note')).toHaveText('Set a stream key first.');

  // A recording's copy records into the same folder: each start makes a new file.
  await addOutput(page, 'record', '/tmp/a');
  await outputRow(page, 'output-3').getByRole('button', { name: 'More for output-3' }).click();
  await page.getByRole('menuitem', { name: 'Duplicate' }).click();
  await expect(dialog.locator('.modal-title')).toHaveText('Output settings');
  await expect(dialog.locator('.modal-sub')).toContainText('output-4 · ');
  await expect(dialog.getByLabel('Folder')).toHaveValue('/tmp/a');
  await dialog.getByRole('button', { name: 'Cancel' }).click();
});

test('an open dialog follows another client\'s change to a field it left alone', async ({ page, context, daemon }) => {
  const other = await context.newPage();
  await openOutputs(page, daemon);
  await openOutputs(other, daemon);
  await addOutput(page, 'record', '/tmp/take-a');

  const dialog = await openOutputSettings(page, 'output-1');
  const path = dialog.getByLabel('Folder');
  await expect(path).toHaveValue('/tmp/take-a');
  const change = async (to) => {
    const theirs = await openOutputSettings(other, 'output-1');
    await theirs.getByLabel('Folder').fill(to);
    await theirs.getByRole('button', { name: 'Save' }).click();
    await expect(theirs).toHaveCount(0);
  };
  await change('/tmp/take-b');
  await expect(path).toHaveValue('/tmp/take-b');
  // A field the person changed keeps what they typed.
  await path.fill('/tmp/take-mine');
  await change('/tmp/take-c');
  await expect(outputRow(page, 'output-1').locator('.output-row-target')).toContainText('take-c');
  await expect(path).toHaveValue('/tmp/take-mine');
  await dialog.getByRole('button', { name: 'Save' }).click();
  await expect(outputRow(other, 'output-1').locator('.output-row-target')).toContainText('take-mine');
});

test('another client sees outputs come and go', async ({ page, context, daemon }) => {
  const other = await context.newPage();
  await openOutputs(page, daemon);
  await openOutputs(other, daemon);

  await addOutput(page, 'record', '/tmp/a');
  await expect(outputRow(other, 'output-1').locator('.output-row-main')).toHaveAttribute('title', 'Record into /tmp/a');
  await outputRow(other, 'output-1').getByRole('button', { name: 'Start' }).click();
  await expect(outputRow(page, 'output-1').locator('.output-row-state')).toHaveText('Live');
  await outputRow(page, 'output-1').getByRole('button', { name: 'Stop' }).click();
  await expect(outputRow(page, 'output-1').locator('.output-row-state')).toHaveText('Stopped');
  await deleteOutput(page, 'output-1');
  await expect(outputRow(other, 'output-1')).toHaveCount(0);
});
