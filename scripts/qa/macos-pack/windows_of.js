// osascript -l JavaScript windows_of.js <pid>: sizes of the on-screen windows of the process.
ObjC.import('CoreGraphics');
function run(argv) {
  const pid = parseInt(argv[0], 10);
  const list = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0)));
  return list
    .filter((w) => w.kCGWindowOwnerPID === pid && w.kCGWindowLayer === 0)
    .map((w) => `${w.kCGWindowBounds.Width}x${w.kCGWindowBounds.Height}`)
    .join(' ');
}
