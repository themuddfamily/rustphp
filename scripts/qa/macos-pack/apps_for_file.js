// osascript -l JavaScript apps_for_file.js <file>: the applications Launch Services offers
// for the file (Finder's Open With list), one path per line.
ObjC.import('AppKit');
function run(argv) {
  const url = $.NSURL.fileURLWithPath(argv[0]);
  const apps = $.NSWorkspace.sharedWorkspace.URLsForApplicationsToOpenURL(url);
  const out = [];
  for (let i = 0; i < apps.count; i++) out.push(ObjC.unwrap(apps.objectAtIndex(i).path));
  return out.join('\n');
}
