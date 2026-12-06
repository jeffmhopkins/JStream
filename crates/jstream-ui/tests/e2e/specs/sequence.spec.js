// The Sequence panel against the mock engine, which stores and plays timelines but
// keeps no clock (jstream-control's README): making a sequence, its lanes and points,
// Play and Stop (and Space), clicks that come before the engine has answered the last one, and the
// on/off gestures: a switch lane's bars and the Events lane's chips.
import { test, expect, connect, showPanel, liveSources } from '../fixtures.js';

/** Routes the page's WebSocket: every request it sends is recorded, and every message
 * the engine sends waits `delay` ms first, as a busy engine or a large collection makes
 * it wait. Returns `sent(type)`, the edits and actions of that type sent so far. Call it
 * before `connect`. */
async function slowEngine(page, delay) {
  const requests = [];
  await page.routeWebSocket(/.*/, (ws) => {
    const server = ws.connectToServer();
    ws.onMessage((message) => {
      if (typeof message === 'string') {
        try {
          requests.push(JSON.parse(message));
        } catch {
          // Not JSON: nothing to record.
        }
      }
      server.send(message);
    });
    server.onMessage((message) => setTimeout(() => ws.send(message), delay));
  });
  const find = (value, type, out) => {
    if (Array.isArray(value)) value.forEach((v) => find(v, type, out));
    else if (value && typeof value === 'object') {
      if (value.type === type) out.push(value);
      Object.values(value).forEach((v) => find(v, type, out));
    }
    return out;
  };
  return { sent: (type) => find(requests, type, []) };
}

/** Shows the Sequence panel with room for its lanes, makes a sequence in the selected
 * scene (Main) and adds a lane on a new channel `name`. Returns the panel. */
async function sequenceWithLane(page, name) {
  // The default layout doesn't show it: View shows it, in the bottom dock.
  await page.locator('header.app-header').getByRole('button', { name: 'View' }).click();
  await page.getByRole('menu', { name: 'View' }).getByRole('menuitemcheckbox', { name: /Sequence/ }).click();
  await page.keyboard.press('Escape');
  await showPanel(page, 'Sequence');
  // The bottom dock opens short: pull it up so the lanes show.
  const splitter = page.getByRole('separator', { name: 'Resize bottom dock' });
  const box = await splitter.boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width / 2, box.y - 400, { steps: 4 });
  await page.mouse.up();
  const panel = page.locator('.seq-panel');
  // A sequence belongs to the selected scene: wait for the first snapshot to pick one.
  await expect(page.locator('li.tree-row', { hasText: 'Main' }).first()).toHaveClass(/selected/);
  await panel.getByRole('button', { name: '+ New sequence' }).click();
  await expect(panel.getByRole('combobox', { name: 'Sequence', exact: true })).toHaveValue('seq_1');
  await panel.getByRole('button', { name: /Add lane/ }).click();
  await page.getByRole('searchbox', { name: 'Search channels and settings' }).fill(name);
  await page.getByRole('button', { name: `+ New channel “${name}”` }).click();
  await expect(panel.locator('.seq-lane-name', { hasText: name })).toBeVisible();
  return panel;
}

test.describe('Sequence panel', () => {
  test.use({ viewport: { width: 1600, height: 1000 } });

  // Each click is built on what the one before it did, even while the engine hasn't
  // answered: two quick double-clicks add two points, two clicks on M leave the lane
  // as it was, and a second click on Play stops what the first started instead of
  // starting it again.
  test('a click before the engine answers the last one builds on it', async ({ page, daemon }) => {
    const calls = await slowEngine(page, 300);
    await connect(page, daemon);
    const panel = await sequenceWithLane(page, 'Glow');
    const lane = panel.locator('.seq-lane:not(.seq-events)').first();
    // The new lane holds its channel's level at its end: one point.
    await expect(lane.locator('.seq-dot')).toHaveCount(1);

    const area = await lane.locator('.seq-area').boundingBox();
    await page.mouse.dblclick(area.x + area.width * 0.25, area.y + area.height * 0.5);
    await page.mouse.dblclick(area.x + area.width * 0.5, area.y + area.height * 0.2);
    // Shown at once, before the engine answers.
    await expect(lane.locator('.seq-dot')).toHaveCount(3, { timeout: 250 });
    // And kept once it has: the second edit carried the first point.
    await page.waitForTimeout(1000);
    await expect(lane.locator('.seq-dot')).toHaveCount(3);
    const sets = calls.sent('timeline.set');
    expect(sets.at(-1).timeline.lanes[0].points).toHaveLength(3);

    const mute = lane.getByRole('button', { name: 'M', exact: true });
    await mute.click();
    await mute.click();
    await page.waitForTimeout(1000);
    await expect(lane).not.toHaveClass(/\boff\b/);
    expect(calls.sent('timeline.set').at(-1).timeline.lanes[0].on).not.toBe(false);

    const play = panel.locator('.seq-play');
    await play.click();
    await expect(play).toHaveText(/Stop/, { timeout: 250 });
    await play.click();
    await expect(play).toHaveText(/Play/, { timeout: 250 });
    await page.waitForTimeout(1000);
    expect(calls.sent('timeline.play')).toHaveLength(1);
    expect(calls.sent('timeline.stop')).toHaveLength(1);
    await expect(play).toHaveText(/Play/);
  });

  // Learn MIDI binds the next pad played to start the sequence, as a MIDI trigger in
  // the collection's bindings; its chip lists it beside the sequence's own triggers,
  // and its ✕ unbinds it.
  test('Learn MIDI binds the next pad played to start the sequence', async ({ page, daemon }) => {
    const arriving = await liveSources(page);
    const pad = (note, count) => ({ input: 'Pads', channel: 10, note, velocity: 100, count });
    arriving({ notes: [pad(36, 4)] });
    await connect(page, daemon);
    const panel = await sequenceWithLane(page, 'Glow');
    await panel.getByRole('button', { name: 'Learn a MIDI trigger that starts it' }).click();
    const dialog = page.getByRole('dialog', { name: 'Learn a MIDI trigger that starts it' });
    const form = dialog.getByRole('group', { name: 'New MIDI trigger' });
    await form.getByRole('button', { name: 'Learn' }).click();
    await expect(form.getByRole('button', { name: 'Play a pad or move a control…' })).toBeVisible();
    arriving({ notes: [pad(38, 6)] });
    await expect(form.getByRole('textbox', { name: 'Number, 0 to 127' })).toHaveValue('38');
    await form.getByRole('button', { name: 'Next' }).click();
    await expect(dialog).toHaveCount(0);
    const chip = panel.locator('.seq-chip.binding');
    await expect(chip).toHaveCount(1);
    await expect(chip).toContainText('Note 38');
    // Only on the side it was learned for.
    await expect(panel.locator('.seq-trigger-group').nth(1).locator('.seq-chip.binding')).toHaveCount(0);
    await chip.getByRole('button', { name: 'Remove this trigger' }).click();
    await expect(chip).toHaveCount(0);
  });

  // Space plays or stops the open sequence while the panel has the focus, but not
  // while a field in it has the focus, where it types.
  test('Space plays and stops the sequence while the panel has the focus', async ({ page, daemon }) => {
    const calls = await slowEngine(page, 0);
    await connect(page, daemon);
    const panel = await sequenceWithLane(page, 'Glow');
    const play = panel.locator('.seq-play');
    await expect(play).toHaveText(/Play/);
    // A click on the bar's empty middle gives the panel the focus.
    const gap = await panel.locator('.seq-spacer').boundingBox();
    const bar = await panel.locator('.seq-bar').boundingBox();
    await page.mouse.click(gap.x + gap.width / 2, bar.y + bar.height / 2);
    await page.keyboard.press('Space');
    await expect(play).toHaveText(/Stop/);
    await page.keyboard.press('Space');
    await expect(play).toHaveText(/Play/);
    expect(calls.sent('timeline.play')).toHaveLength(1);
    expect(calls.sent('timeline.stop')).toHaveLength(1);
    // In the Length field, Space is the field's.
    await panel.getByRole('textbox', { name: 'Length' }).focus();
    await page.keyboard.press('Space');
    await page.waitForTimeout(300);
    await expect(play).toHaveText(/Play/);
    expect(calls.sent('timeline.play')).toHaveLength(1);
  });

  // Several points at once: a box dragged across a lane's empty part selects the points
  // in it, Ctrl+C and Ctrl+V copy them to the spot last clicked, and Delete removes
  // them. The arrow keys move a focused point, one edit a press.
  test('points are selected by a box, copied, pasted, deleted and nudged', async ({ page, daemon }) => {
    const calls = await slowEngine(page, 0);
    await connect(page, daemon);
    const panel = await sequenceWithLane(page, 'Glow');
    const lane = panel.locator('.seq-lane:not(.seq-events)').first();
    const dots = lane.locator('.seq-dot');
    const area = await lane.locator('.seq-area').boundingBox();
    const at = (fx, fy) => [area.x + area.width * fx, area.y + area.height * fy];
    await page.mouse.dblclick(...at(0.1, 0.5));
    await page.mouse.dblclick(...at(0.2, 0.3));
    await expect(dots).toHaveCount(3);
    // A box around the two new points.
    await page.mouse.move(...at(0.05, 0.05));
    await page.mouse.down();
    await page.mouse.move(...at(0.15, 0.5), { steps: 3 });
    await page.mouse.move(...at(0.25, 0.95), { steps: 3 });
    await page.mouse.up();
    await expect(lane.locator('.seq-dot.selected')).toHaveCount(2);
    await page.keyboard.press('Control+c');
    // A click at 60 % puts the cursor there and lets go of the selection.
    await page.mouse.click(...at(0.6, 0.5));
    await expect(lane.locator('.seq-dot.selected')).toHaveCount(0);
    await expect(panel.locator('.seq-cursor')).toHaveCount(1);
    await page.keyboard.press('Control+v');
    await expect(dots).toHaveCount(5);
    // Select the pasted pair with a box, and delete them in one edit.
    const before = calls.sent('timeline.set').length;
    await page.mouse.move(...at(0.55, 0.05));
    await page.mouse.down();
    await page.mouse.move(...at(0.75, 0.95), { steps: 4 });
    await page.mouse.up();
    await expect(lane.locator('.seq-dot.selected')).toHaveCount(2);
    await page.keyboard.press('Delete');
    await expect(dots).toHaveCount(3);
    expect(calls.sent('timeline.set').length).toBe(before + 1);

    // The arrow keys move the focused point, and it keeps the focus.
    const first = dots.first();
    await first.focus();
    const was = calls.sent('timeline.set').at(-1).timeline.lanes[0].points[0].at_ms;
    await page.keyboard.press('ArrowRight');
    await page.keyboard.press('ArrowRight');
    await expect.poll(() => calls.sent('timeline.set').at(-1).timeline.lanes[0].points[0].at_ms).toBe(was + 200);
    await expect(lane.locator('.seq-dot:focus')).toHaveCount(1);
  });

  // The ruler: a drag of its right end sets the length; a drag along it while the
  // sequence doesn't play previews the lanes' values without playing.
  test('the length drags on the ruler and a scrub previews without playing', async ({ page, daemon }) => {
    const calls = await slowEngine(page, 0);
    await connect(page, daemon);
    const panel = await sequenceWithLane(page, 'Glow');
    const ruler = await panel.locator('.seq-ruler').boundingBox();
    const grip = await panel.locator('.seq-end-grip').boundingBox();
    await page.mouse.move(grip.x + grip.width / 2, grip.y + grip.height / 2);
    await page.mouse.down();
    await page.mouse.move(ruler.x + ruler.width / 2, grip.y + grip.height / 2, { steps: 5 });
    await expect(panel.locator('.seq-stretch')).toHaveCount(1);
    await page.mouse.up();
    await expect(panel.locator('.seq-stretch')).toHaveCount(0);
    const length = calls.sent('timeline.set').at(-1).timeline.duration_ms;
    expect(length).toBeGreaterThan(1000);
    expect(length).toBeLessThan(10000);
    expect(length % 100).toBe(0);

    const y = ruler.y + ruler.height / 2;
    await page.mouse.move(ruler.x + 10, y);
    await page.mouse.down();
    await page.mouse.move(ruler.x + ruler.width * 0.3, y, { steps: 6 });
    await page.mouse.move(ruler.x + ruler.width * 0.6, y, { steps: 6 });
    await page.mouse.up();
    await expect.poll(() => calls.sent('channel.set_value').length).toBeGreaterThan(0);
    expect(calls.sent('timeline.play')).toHaveLength(0);
    expect(calls.sent('timeline.seek')).toHaveLength(0);
    await expect(panel.locator('.seq-play')).toHaveText(/Play/);
  });

  // A trigger can't watch a channel the sequence's own lanes drive: the engine refuses
  // it, so the editor doesn't offer it.
  test('a trigger is never offered a channel its own lanes drive', async ({ page, daemon }) => {
    await connect(page, daemon);
    const panel = await sequenceWithLane(page, 'Glow');
    await panel.getByRole('button', { name: 'Add a trigger that starts it' }).click();
    const editor = page.getByRole('dialog', { name: 'New trigger' });
    await expect(editor.getByRole('combobox', { name: 'Which' })).toHaveText('None yet');
    await editor.getByRole('button', { name: 'Cancel' }).click();
    // Another channel is offered.
    await panel.getByRole('button', { name: /Add lane/ }).click();
    await page.getByRole('searchbox', { name: 'Search channels and settings' }).fill('Dim');
    await page.getByRole('button', { name: '+ New channel “Dim”' }).click();
    await panel.locator('.seq-lane:not(.seq-events)').nth(1).getByRole('button', { name: 'Remove this lane' }).click();
    await expect(panel.locator('.seq-lane-name', { hasText: 'Dim' })).toHaveCount(0);
    await panel.getByRole('button', { name: 'Add a trigger that starts it' }).click();
    await expect(editor.getByRole('combobox', { name: 'Which' }).locator('option')).toHaveText(['Dim']);
    await editor.getByRole('button', { name: 'Add trigger' }).click();
    await expect(panel.locator('.seq-chip')).toHaveText([/Dim rises/]);

    // Dim's card lists the trigger that reads it, which opens the sequence.
    await page.locator('header.app-header').getByRole('button', { name: 'View' }).click();
    await page.getByRole('menu', { name: 'View' }).getByRole('menuitemcheckbox', { name: 'Channels', exact: true }).click();
    await page.keyboard.press('Escape');
    const channels = page.locator('.chan-panel');
    await channels.getByLabel('Search channels').fill('Dim');
    await channels.getByRole('button', { name: /^Dim/ }).first().click();
    await expect(channels.getByLabel('Channel name')).toHaveValue('Dim');
    const trigger = channels.locator('.chan-row', { hasText: 'Starts Sequence 1' });
    await expect(trigger).toContainText('when Dim rises');
    await trigger.click();
    await expect(panel.getByRole('combobox', { name: 'Sequence', exact: true })).toHaveValue('seq_1');
  });

  // A switch lane's bars: a double-click in a gap adds one,
  // its body moves it, its ends change it, a click or a right-click opens its menu, and
  // Delete removes it. Each gesture is one timeline.set, and the lane stays a switch.
  test('a switch lane bar is added, moved, stretched and deleted by hand', async ({ page, daemon }) => {
    const calls = await slowEngine(page, 0);
    await connect(page, daemon);
    const panel = await sequenceWithLane(page, 'Lamp');
    const lane = panel.locator('.seq-lane:not(.seq-events)').first();
    // The mock's scene has no on/off settings to offer: make the lane a switch by
    // hand, its one point held at 0. A click on a point opens its menu.
    await lane.locator('.seq-dot').click();
    const pointMenu = page.getByRole('menu', { name: 'Point' });
    await pointMenu.getByRole('textbox', { name: 'Point value' }).fill('0');
    await pointMenu.getByRole('textbox', { name: 'Point value' }).press('Enter');
    await lane.locator('.seq-dot').click();
    await pointMenu.getByRole('menuitem', { name: 'Hold, then jump' }).click();
    await expect(lane.locator('.seq-lane-meta')).toContainText('Switch');
    await expect(lane.locator('.seq-dot')).toHaveCount(0);
    const bars = lane.locator('.seq-switch-bar');
    await expect(bars).toHaveCount(0);

    const area = await lane.locator('.seq-area').boundingBox();
    const x = (ms) => area.x + (area.width * ms) / 6000;
    const y = area.y + area.height / 2;
    // A double-click in a gap adds a one-second bar there.
    await page.mouse.dblclick(x(1000), y);
    await expect(bars).toHaveCount(1);
    await expect(bars.first()).toHaveAccessibleName('On from 1 s to 2 s');
    // In a bar, it adds nothing.
    let sets = calls.sent('timeline.set').length;
    await page.mouse.dblclick(x(1500), y);
    await page.waitForTimeout(300);
    expect(calls.sent('timeline.set')).toHaveLength(sets);
    await expect(bars).toHaveCount(1);

    // Its body moves it, keeping its length, as one edit.
    const drag = async (from, to) => {
      await page.mouse.move(from, y);
      await page.mouse.down();
      await page.mouse.move(to, y, { steps: 6 });
      await page.mouse.up();
    };
    sets = calls.sent('timeline.set').length;
    await drag(x(1500), x(3500));
    await expect(bars.first()).toHaveAccessibleName('On from 3 s to 4 s');
    expect(calls.sent('timeline.set')).toHaveLength(sets + 1);
    // Its ends change where it switches on and off.
    const box = await bars.first().boundingBox();
    await drag(box.x + box.width - 1, x(5000));
    await expect(bars.first()).toHaveAccessibleName('On from 3 s to 5 s');
    await drag(box.x + 1, x(2000));
    await expect(bars.first()).toHaveAccessibleName('On from 2 s to 5 s');
    // Dragged past the end, it stops there.
    await drag(x(3000), x(5900));
    await expect(bars.first()).toHaveAccessibleName('On from 3 s to 6 s');
    // What was sent: off from the start, on at 3 s, held on to the end.
    const points = calls.sent('timeline.set').at(-1).timeline.lanes[0].points;
    expect(points.map((p) => [p.at_ms, p.value, p.curve])).toEqual([[0, 0, 'hold'], [3000, 1, 'hold']]);

    // A second bar stops a tenth of a second short of the first: two bars never join.
    await page.mouse.dblclick(x(500), y);
    await expect(bars).toHaveCount(2);
    await drag(x(1000), x(4000));
    await expect(bars.first()).toHaveAccessibleName('On from 1.9 s to 2.9 s');

    // A click opens its menu; typed times are kept between its neighbours.
    await bars.first().click();
    const barMenu = page.getByRole('menu', { name: 'Bar' });
    await expect(barMenu.getByRole('menuitem')).toHaveText(['Delete bar']);
    await barMenu.getByRole('textbox', { name: 'Switches off at' }).fill('9');
    await barMenu.getByRole('textbox', { name: 'Switches off at' }).press('Enter');
    await expect(bars.first()).toHaveAccessibleName('On from 1.9 s to 2.9 s');
    await bars.first().click();
    await barMenu.getByRole('textbox', { name: 'Switches on at' }).fill('0.5');
    await barMenu.getByRole('textbox', { name: 'Switches on at' }).press('Enter');
    await expect(bars.first()).toHaveAccessibleName('On from 0.5 s to 2.9 s');
    // A right-click opens it too, and deletes from it.
    await bars.first().click({ button: 'right' });
    await barMenu.getByRole('menuitem', { name: 'Delete bar' }).click();
    await expect(bars).toHaveCount(1);
    // Delete removes a focused bar; the lane stays a switch with none.
    await bars.first().focus();
    await page.keyboard.press('Delete');
    await expect(bars).toHaveCount(0);
    await expect(lane.locator('.seq-lane-meta')).toContainText('Switch');
  });

  // An on/off event answers the same gestures as a point:
  // a click or a right-click opens it, a drag moves it, Delete removes it.
  test('an on/off event opens on a click or a right-click and moves on a drag', async ({ page, daemon }) => {
    await connect(page, daemon);
    const panel = await sequenceWithLane(page, 'Lamp');
    const events = panel.locator('.seq-events-area');
    const area = await events.boundingBox();
    const x = (ms) => area.x + (area.width * ms) / 6000;
    const y = area.y + area.height / 2;
    await page.mouse.dblclick(x(1000), y);
    const editor = page.getByRole('dialog', { name: 'Event' });
    await editor.getByRole('combobox').first().selectOption({ label: 'Switch a channel on' });
    await editor.getByRole('button', { name: /Add/ }).click();
    const chip = panel.locator('.seq-event');
    await expect(chip).toHaveText([/Lamp/]);
    await chip.click({ button: 'right' });
    await expect(editor).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(editor).toHaveCount(0);
    await chip.click();
    await expect(editor).toBeVisible();
    await page.keyboard.press('Escape');
    const box = await chip.boundingBox();
    await page.mouse.move(box.x + 4, y);
    await page.mouse.down();
    await page.mouse.move(x(3000) + 4, y, { steps: 6 });
    await page.mouse.up();
    await expect(editor).toHaveCount(0);
    await expect(chip).toHaveAttribute('title', /at 3 s/);
    await chip.focus();
    await page.keyboard.press('Delete');
    await expect(chip).toHaveCount(0);
  });

  // The zoom bar along the foot, as the Show panel's: + zooms in from the keyboard, the
  // ruler's ticks get finer, a double-click on a zoomed lane still lands where it was
  // clicked, Ctrl+wheel zooms and a double-click on the bar shows the whole sequence.
  test('the zoom bar zooms and scrolls the lanes', async ({ page, daemon }) => {
    await connect(page, daemon);
    const panel = await sequenceWithLane(page, 'Haze');
    const bar = panel.getByRole('scrollbar', { name: 'The part of the sequence in view' });
    await expect(panel.locator('.seq-zoom-label')).toHaveText('Whole sequence · 6 s');
    const clip = panel.locator('.seq-ruler-row .seq-clip');
    const ruler = panel.locator('.seq-ruler');
    const width = async (l) => (await l.boundingBox()).width;
    expect(Math.abs((await width(ruler)) - (await width(clip)) + 16)).toBeLessThan(1);
    await expect(ruler.locator('.seq-tick', { hasText: /^0\.2 s$/ })).toHaveCount(0);

    // Zoomed in about four times, at the start.
    await bar.focus();
    for (let n = 0; n < 6; n += 1) await page.keyboard.press('+');
    await page.keyboard.press('Home');
    expect(await width(ruler)).toBeGreaterThan(3 * (await width(clip)));
    await expect(ruler.locator('.seq-tick', { hasText: /^0\.2 s$/ })).toHaveCount(1);
    const thumb = await panel.locator('.show-thumb').boundingBox();
    expect(thumb.width).toBeLessThan((await bar.boundingBox()).width / 3);

    // A double-click at half a second, on the zoomed lane, adds a point there.
    const lane = panel.locator('.seq-lane:not(.seq-events)').first();
    const area = await lane.locator('.seq-area').boundingBox();
    await page.mouse.dblclick(area.x + (area.width * 500) / 6000, area.y + area.height / 2);
    await expect(lane.locator('.seq-dot')).toHaveCount(2);
    await expect(lane.getByRole('button', { name: /^0\.5 s · / })).toHaveCount(1);

    // A double-click on the bar shows it all again; Ctrl+wheel over the lanes zooms in.
    await bar.dblclick();
    expect(Math.abs((await width(ruler)) - (await width(clip)) + 16)).toBeLessThan(1);
    const c = await clip.boundingBox();
    await page.mouse.move(c.x + c.width / 2, area.y + area.height / 2);
    await page.keyboard.down('Control');
    await page.mouse.wheel(0, -400);
    await page.keyboard.up('Control');
    await expect.poll(() => width(ruler)).toBeGreaterThan(1.5 * c.width);

    if (process.env.JSTREAM_E2E_SHOTS) {
      await panel.screenshot({ path: `${process.env.JSTREAM_E2E_SHOTS}/sequence-zoom.png` });
    }
  });
});

// Lane names as paths (channel_path.rs): lanes whose channels share a path's first parts
// sit under a header that folds them, each showing the rest of its name, and the names'
// column and the lanes' rows take a drag, kept with the dock (seq_layout.rs).
test.describe('Sequence lane names', () => {
  test.use({ viewport: { width: 1600, height: 1000 } });

  /** Adds a lane on a new channel `name` to the open sequence. */
  async function addLane(page, panel, name) {
    await panel.getByRole('button', { name: /Add lane/ }).click();
    await page.getByRole('searchbox', { name: 'Search channels and settings' }).fill(name);
    await page.getByRole('button', { name: `+ New channel “${name}”` }).click();
    await expect(panel.getByRole('button', { name, exact: true })).toBeVisible();
  }

  test('lanes group by their paths and a group folds', async ({ page, daemon }) => {
    await connect(page, daemon);
    const panel = await sequenceWithLane(page, 'Ship.Cabin.Light');
    await addLane(page, panel, 'Stage power');
    await addLane(page, panel, 'Ship.Cabin.Door');
    await addLane(page, panel, 'Ship.Engine.Glow');
    const groups = panel.locator('.seq-group');
    await expect(groups.locator('.seq-group-name')).toHaveText(['Ship', 'Cabin']);
    await expect(groups.locator('.seq-group-count')).toHaveText(['3 lanes', '2 lanes']);
    // Each lane shows its path below its group; one alone under a part keeps the rest.
    await expect(panel.locator('.seq-lane:not(.seq-events) .seq-lane-name')).toHaveText([
      'Light',
      'Door',
      'Engine.Glow',
      'Stage power',
    ]);
    // Folding Cabin hides its two lanes, and the fold is kept.
    await panel.getByRole('button', { name: /^Cabin \d/ }).click();
    await expect(panel.getByRole('button', { name: /^Cabin \d/ })).toHaveAttribute('aria-expanded', 'false');
    await expect(panel.getByRole('button', { name: 'Ship.Cabin.Light', exact: true })).toBeHidden();
    await expect(panel.getByRole('button', { name: 'Ship.Engine.Glow', exact: true })).toBeVisible();
    const kept = await page.evaluate(() => localStorage.getItem('jstream.sequence.folds'));
    expect(JSON.parse(kept)).toEqual(['seq_1\nShip.Cabin']);
    // Folding Ship hides the rest of it, Cabin's header too.
    await panel.getByRole('button', { name: /^Ship \d/ }).click();
    await expect(panel.getByRole('button', { name: /^Cabin \d/ })).toBeHidden();
    await expect(panel.getByRole('button', { name: 'Stage power', exact: true })).toBeVisible();
  });

  test('a lane moves by its grip, and a group renames every lane under it', async ({ page, daemon }) => {
    await connect(page, daemon);
    const panel = await sequenceWithLane(page, 'Ship.Cabin.Light');
    await addLane(page, panel, 'Stage power');
    await addLane(page, panel, 'Ship.Cabin.Door');
    await addLane(page, panel, 'Ship.Engine.Glow');
    const names = panel.locator('.seq-lane:not(.seq-events) .seq-lane-name');
    await expect(names).toHaveText(['Light', 'Door', 'Engine.Glow', 'Stage power']);

    // Door's grip dropped on the top half of Light puts it first.
    const grip = panel.getByRole('button', { name: 'Move the lane Ship.Cabin.Door' });
    const from = await grip.boundingBox();
    const light = await panel.locator('.seq-lane', { has: page.getByRole('button', { name: 'Ship.Cabin.Light', exact: true }) }).boundingBox();
    await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2);
    await page.mouse.down();
    await page.mouse.move(light.x + 40, light.y + light.height / 4, { steps: 5 });
    await expect(panel.locator('.seq-lane.drop-above')).toHaveCount(1);
    await page.mouse.up();
    await expect(names).toHaveText(['Door', 'Light', 'Engine.Glow', 'Stage power']);
    await expect(panel.locator('.drop-above, .drop-below')).toHaveCount(0);

    // Alt+↓ on its grip moves it back past Light.
    await panel.getByRole('button', { name: 'Move the lane Ship.Cabin.Door' }).focus();
    await page.keyboard.press('Alt+ArrowDown');
    await expect(names).toHaveText(['Light', 'Door', 'Engine.Glow', 'Stage power']);
    await expect(panel.getByRole('button', { name: 'Move the lane Ship.Cabin.Door' })).toBeFocused();

    // A double-click on Cabin's header renames it in both its lanes' channels.
    await panel.getByRole('button', { name: /^Cabin \d/ }).dblclick();
    const field = panel.getByRole('textbox', { name: 'Group name' });
    await expect(field).toHaveValue('Cabin');
    await field.fill('Cockpit');
    await field.press('Enter');
    await expect(panel.locator('.seq-group .seq-group-name')).toHaveText(['Ship', 'Cockpit']);
    await expect(panel.getByRole('button', { name: 'Ship.Cockpit.Light', exact: true })).toBeVisible();
    await expect(panel.getByRole('button', { name: 'Ship.Cockpit.Door', exact: true })).toBeVisible();
    await expect(panel.getByRole('button', { name: 'Ship.Engine.Glow', exact: true })).toBeVisible();
  });

  test('the names column and the rows resize, and are kept', async ({ page, daemon }) => {
    await connect(page, daemon);
    const panel = await sequenceWithLane(page, 'Glow');
    const lane = panel.locator('.seq-lane:not(.seq-events)').first();
    const head = lane.locator('.seq-lane-head');
    expect((await head.boundingBox()).width).toBeCloseTo(220, 0);
    const drag = async (grip, dx, dy) => {
      const box = await grip.boundingBox();
      const x = box.x + box.width / 2;
      const y = box.y + box.height / 2;
      await page.mouse.move(x, y);
      await page.mouse.down();
      await page.mouse.move(x + dx, y + dy, { steps: 4 });
      await page.mouse.up();
    };
    await drag(panel.getByRole('separator', { name: 'Resize the lane names' }), 100, 0);
    expect((await head.boundingBox()).width).toBeCloseTo(320, 0);
    const area = lane.locator('.seq-area');
    expect((await area.boundingBox()).height).toBeCloseTo(52, 0);
    await drag(lane.getByRole('separator', { name: "Resize the lanes' rows" }), 0, 40);
    expect((await area.boundingBox()).height).toBeCloseTo(92, 0);
    const dock = JSON.parse(await page.evaluate(() => localStorage.getItem('jstream.dock')));
    expect(dock.sequence).toEqual({ names: 320, rows: 92 });
    // Low rows show the name alone; the keyboard steps the size, Home resets it.
    await drag(lane.getByRole('separator', { name: "Resize the lanes' rows" }), 0, -200);
    expect((await area.boundingBox()).height).toBeCloseTo(20, 0);
    await expect(lane.locator('.seq-lane-meta')).toBeHidden();
    const names = panel.getByRole('separator', { name: 'Resize the lane names' });
    await names.focus();
    await page.keyboard.press('ArrowLeft');
    expect((await head.boundingBox()).width).toBeCloseTo(312, 0);
    await page.keyboard.press('Home');
    expect((await head.boundingBox()).width).toBeCloseTo(220, 0);
    // A reload keeps the sizes.
    await page.reload();
    await connect(page, daemon);
    const dockAfter = JSON.parse(await page.evaluate(() => localStorage.getItem('jstream.dock')));
    expect(dockAfter.sequence).toEqual({ names: 220, rows: 20 });
  });
});
