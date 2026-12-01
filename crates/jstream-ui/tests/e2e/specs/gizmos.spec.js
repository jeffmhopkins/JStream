// 3D scenes' move and rotate gizmos (canvas/gizmo.rs): none in Select, the selected
// item's arrows with the Move tool slide it along a scene axis, and its rings with the Turn tool turn it by
// one of its angles, each drag one undoable edit.
import { test, expect, connect, recordCalls, rev } from '../fixtures.js';

/** Where canvas point (`x`, `y`) is on the screen. */
async function onScreen(page, x, y) {
  const m = await page.locator('svg.stage-overlay').evaluate((svg) => {
    const { a, d, e, f } = svg.getScreenCTM();
    return { a, d, e, f };
  });
  return { x: x * m.a + m.e, y: y * m.d + m.f };
}

/** The points of the `index`th gizmo handle's first line, in canvas pixels. */
async function handlePoints(page, index) {
  const points = await page
    .locator('.stage-overlay .gizmo .gizmo-handle')
    .nth(index)
    .locator('polyline')
    .first()
    .getAttribute('points');
  return points.trim().split(/\s+/).map((pair) => pair.split(',').map(Number));
}

/** Gives the shown scene the camera that frames the canvas as it is. */
async function make3d(page) {
  const margin = await onScreen(page, -10, 540);
  await page.mouse.click(margin.x, margin.y, { button: 'right' });
  await page
    .getByRole('menu', { name: 'Context menu' })
    .getByRole('menuitem', { name: 'Scene properties…' })
    .click();
  const dialog = page.getByRole('dialog', { name: 'Scene properties' });
  await dialog.getByRole('checkbox', { name: '3D camera' }).check();
  await dialog.getByRole('button', { name: 'OK' }).click();
  await expect(dialog).toBeHidden();
}

/** Drags from canvas point `from` by `dx`, `dy` screen pixels, in steps. */
async function drag(page, from, dx, dy) {
  const at = await onScreen(page, from[0], from[1]);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await page.mouse.move(at.x + dx, at.y + dy, { steps: 8 });
  await page.mouse.up();
}

test('the move arrows slide an item along one axis, the rings turn it', async ({ page, daemon }) => {
  const calls = await recordCalls(page);
  await connect(page, daemon);
  await make3d(page);
  const gizmo = page.locator('.stage-overlay .gizmo');
  await expect(gizmo).toHaveCount(0);

  // A 3D scene starts in Select (#1962): a click selects the item, shows no gizmo, and a
  // drag on it moves nothing.
  const centre = await onScreen(page, 960, 540);
  await page.mouse.click(centre.x + 30, centre.y + 25);
  await expect(page.getByRole('button', { name: 'Select' })).toHaveAttribute('aria-pressed', 'true');
  await expect(gizmo).toHaveCount(0);
  const selectRev = await rev(page);
  await drag(page, [990, 565], 80, 40);
  await page.waitForTimeout(300);
  expect(await rev(page)).toBe(selectRev);
  expect(calls.sent('item.set_geometry')).toHaveLength(0);

  // With the Move tool (V), the selected item shows three arrows.
  await page.keyboard.press('v');
  await expect(gizmo).toHaveCount(1);
  await expect(gizmo.locator('.gizmo-handle')).toHaveCount(3);

  // The x arrow, dragged right, moves the item along x only, as one commit.
  const startRev = await rev(page);
  const [[x0, y0], [x1]] = await handlePoints(page, 0);
  expect(x1).toBeGreaterThan(x0 + 10);
  await drag(page, [(x0 + x1) / 2, y0], 100, 30);
  await expect.poll(() => rev(page)).toBe(startRev + 1);
  const moved = calls.sent('item.set_geometry').at(-1).geometry;
  expect(moved.center.x).toBeGreaterThan(1000);
  expect(moved.center.y).toBeCloseTo(540, 3);
  expect(moved.depth_px ?? 0).toBeCloseTo(0, 3);

  // The Turn tool swaps them for three rings; the roll ring, dragged a quarter round
  // from its right to its bottom, turns the item by about 90°.
  await page.keyboard.press('r');
  await expect(gizmo.locator('.gizmo-handle')).toHaveCount(3);
  const ring = await handlePoints(page, 2);
  const xs = ring.map(([x]) => x);
  const ys = ring.map(([, y]) => y);
  const [cx, cy] = [(Math.min(...xs) + Math.max(...xs)) / 2, (Math.min(...ys) + Math.max(...ys)) / 2];
  const radius = (Math.max(...xs) - Math.min(...xs)) / 2;
  const from = await onScreen(page, cx + radius, cy);
  const to = await onScreen(page, cx, cy + radius);
  const mid = await onScreen(page, cx + radius * 0.7, cy + radius * 0.7);
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(mid.x, mid.y, { steps: 6 });
  await page.mouse.move(to.x, to.y, { steps: 6 });
  await expect(gizmo.locator('.readout text')).toHaveText(/^Roll \+(8\d|9\d)\.\d°$/);
  await page.mouse.up();
  await expect.poll(() => rev(page)).toBe(startRev + 2);
  const turned = calls.sent('item.set_geometry').at(-1).geometry;
  expect(Math.abs(turned.rotation_deg - 90)).toBeLessThan(3);
  expect(turned.center.x).toBeCloseTo(moved.center.x, 3);

  // Each drag is one undo step.
  await page.locator('.preview.stage').focus();
  await page.keyboard.press('Control+z');
  await expect.poll(() => rev(page)).toBe(startRev + 3);

  // The Depth tool and camera mode show no gizmo.
  await page.keyboard.press('d');
  await expect(gizmo).toHaveCount(0);
  await page.keyboard.press('v');
  await expect(gizmo).toHaveCount(1);
  await page.keyboard.press('k');
  await expect(gizmo).toHaveCount(0);
});
