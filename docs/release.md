# Release checklist

This is an operator checklist, not authorization to run or publish. CI/release
workflows remain disabled with unconditional false job guards. Do not remove those
guards or add publication credentials as part of source completion.

1. Freeze the integrated source revision and record dirty/untracked state. Preserve
   unrelated user files. Resolve source integration before executing final gates.
2. Complete [quality gates](quality.md), recording exact revision, toolchain,
   platform/architecture, dependencies, counts, ignored tests and remaining failures.
   Source-only fixtures and historical screenshots are not current verification.
3. Review `Cargo.lock`, new optional QA resolutions, dependency advisories/licenses,
   vendored code, fonts, grammars, corpus provenance and package notices. Check that
   secrets, trust databases, account tokens and machine-specific paths are absent.
4. Build only the authorized platform artifacts using [packaging recipes](../packaging/README.md).
   Native preview requires platform browser SDK/runtime dependencies. Linux packages,
   Windows Inno Setup and WiX 5.0.2 (with `WixToolset.UI.wixext/5.0.2`) and macOS
   bundle/DMG/sign/notary tools must be explicitly installed.
   A cross-build is not native GUI, input, process-lifecycle or installer proof.
5. Exercise fresh install, upgrade, rollback/recovery, launcher registration,
   file associations, uninstall/data preservation, and portable config separation
   on supported OS/architectures. Test update manifest/hash/signature verification,
   corrupt/partial payload rejection and cancellation. Do not overwrite a real user
   profile during packaging smoke tests.
6. Generate checksums through the existing release checksum tooling; independently
   verify downloaded/candidate artifacts. Sign/notarize only with an authorized
   credential environment. Review release notes for supported features, optional
   dependencies, verified platforms and honest unresolved limitations.
7. Obtain the explicit publication decision for the concrete artifacts and release
   destination. Publishing, pushing tags/branches, enabling CI or updating a public
   manifest is a separate action. Retain local artifacts and evidence until that
   decision; this checklist does not perform any of them.
