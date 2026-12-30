// Runs before exec, without a shell, network or writes to the app (including on a mounted image).
#import <Foundation/Foundation.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <unistd.h>

static NSString *join(NSString *base, NSString *name) {
    return [base stringByAppendingPathComponent:name];
}

static NSString *readText(NSString *file) {
    NSString *s = [NSString stringWithContentsOfFile:file encoding:NSUTF8StringEncoding error:nil];
    return [s stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
}

static NSDictionary *readJSON(NSString *file) {
    NSData *data = [NSData dataWithContentsOfFile:file];
    id obj = data ? [NSJSONSerialization JSONObjectWithData:data options:0 error:nil] : nil;
    return [obj isKindOfClass:NSDictionary.class] ? obj : nil;
}

// Same ordering as update/rel.rs Ver, including beta.10 > beta.2 and stable > prerelease.
static NSArray *version(NSString *tag) {
    NSArray *parts = [tag componentsSeparatedByString:@"-"];
    NSString *core = parts.firstObject;
    if ([core hasPrefix:@"v"]) core = [core substringFromIndex:1];
    NSArray *v = [core componentsSeparatedByString:@"."];
    if (v.count != 3) return nil;
    NSArray *pre = parts.count == 2 ? [parts.lastObject componentsSeparatedByString:@"."] : nil;
    return @[@([v[0] longLongValue]), @([v[1] longLongValue]), @([v[2] longLongValue]),
             @(!pre), @(pre.count > 1 ? [pre[1] longLongValue] : 0),
             @(pre.count > 2 ? [pre[2] longLongValue] : 0)];
}

static BOOL newer(NSString *tag, NSString *current) {
    NSArray *a = version(tag), *b = version(current);
    if (!b) return NO; // preserve an installed custom build
    for (NSUInteger i = 0; i < a.count; ++i) {
        NSComparisonResult cmp = [a[i] compare:b[i]];
        if (cmp != NSOrderedSame) return cmp == NSOrderedDescending;
    }
    return NO;
}

static BOOL mkdirs(NSString *dir) {
    return [NSFileManager.defaultManager createDirectoryAtPath:dir withIntermediateDirectories:YES attributes:nil error:nil];
}

// Always stage beside the destination, even when BACKPLANE_BIN is on a different volume.
static BOOL replace(NSString *dest, BOOL (^writeTemp)(NSString *)) {
    NSString *tmp = join(dest.stringByDeletingLastPathComponent, [@".install-" stringByAppendingString:NSUUID.UUID.UUIDString]);
    if (writeTemp(tmp) && rename(tmp.fileSystemRepresentation, dest.fileSystemRepresentation) == 0) return YES;
    [NSFileManager.defaultManager removeItemAtPath:tmp error:nil];
    return NO;
}

static BOOL commands(NSString *home, NSString *prefix, NSString *build) {
    NSFileManager *fm = NSFileManager.defaultManager;
    NSString *bin = NSProcessInfo.processInfo.environment[@"BACKPLANE_BIN"];
    if (!bin.length) bin = join(home, @".local/bin");
    NSString *guard = join(prefix, @"backplane");
    if (!mkdirs(bin) || !replace(guard, ^BOOL(NSString *tmp) {
        return [fm copyItemAtPath:join(build, @"backplane") toPath:tmp error:nil];
    })) return NO;
    if (![bin.stringByResolvingSymlinksInPath isEqual:prefix.stringByResolvingSymlinksInPath] &&
        !replace(join(bin, @"backplane"), ^BOOL(NSString *tmp) {
        return [fm createSymbolicLinkAtPath:tmp withDestinationPath:guard error:nil];
    })) return NO;
    NSString *quoted = [prefix stringByReplacingOccurrencesOfString:@"'" withString:@"'\\''"];
    NSString *script = [NSString stringWithFormat:@"#!/bin/sh\nP='%@'\nexec \"$P/builds/$(/bin/cat \"$P/CURRENT\")/backplane-gpui\" \"$@\"\n", quoted];
    return replace(join(bin, @"backplane-app"), ^BOOL(NSString *tmp) {
        return [script writeToFile:tmp atomically:NO encoding:NSUTF8StringEncoding error:nil] &&
               chmod(tmp.fileSystemRepresentation, 0755) == 0;
    });
}

static BOOL locked(NSString *file) {
    int fd = open(file.fileSystemRepresentation, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return errno != ENOENT;
    BOOL busy = flock(fd, LOCK_EX | LOCK_NB) != 0;
    close(fd);
    return busy;
}

static NSString *guardHome(NSString *home) {
    NSString *hub = NSProcessInfo.processInfo.environment[@"BACKPLANE_HOME"];
    if (!hub.length) hub = readText(join(home, @".config/backplane/guard-home"));
    return hub.length ? hub : join(home, @"Library/Application Support/Backplane/hub");
}

// A running guard owns CURRENT. Never force an update through active turns or retry a rollback.
static void handoff(NSString *hub, NSString *prefix, NSString *tag) {
    NSString *file = join(hub, @"guard/status.json");
    NSString *running = readJSON(file)[@"build"];
    if (![running isKindOfClass:NSString.class] || !newer(tag, running)) return;
    NSTask *task = [NSTask launchedTaskWithExecutableURL:[NSURL fileURLWithPath:join(prefix, @"backplane")]
        arguments:@[@"hub", @"update", tag, @"--home", hub] error:nil terminationHandler:nil];
    [task waitUntilExit];
    // GPUI follows CURRENT on connect and after probation. Running the staged
    // client early would make it restart immediately into the previous build.
    if (!task || task.terminationStatus != 0)
        NSLog(@"Backplane update deferred by guard, opening CURRENT");
}

int bootstrap(const char *contents, const char *root, const char *user) {
    @autoreleasepool {
        NSString *resources = join(@(contents), @"Resources");
        NSString *tag = readText(join(resources, @"build-tag"));
        if (!tag) return YES; // install.sh's thin app
        if (!version(tag) || [tag containsString:@"/"] || [tag hasPrefix:@"."]) return NO;
        NSString *prefix = @(root), *home = @(user), *hub = guardHome(home);
        NSString *builds = join(prefix, @"builds"), *build = join(builds, tag);
        NSString *pointer = join(prefix, @"CURRENT");
        if (!prefix.isAbsolutePath || !mkdirs(builds) || !mkdirs(join(prefix, @"app-update"))) return NO;

        // Serialize Finder launches across handoff. Only hold the Rust updater's lock during
        // publication, never while waiting for a guard that takes that same lock.
        int install = open(join(prefix, @".install.lock").fileSystemRepresentation, O_CREAT | O_RDWR | O_CLOEXEC, 0600);
        if (install < 0 || flock(install, LOCK_EX)) return NO;
        int state = open(join(prefix, @"app-update/state.lock").fileSystemRepresentation, O_CREAT | O_RDWR | O_CLOEXEC, 0600);
        if (state < 0 || flock(state, LOCK_EX)) return NO;
        @try {
            NSFileManager *fm = NSFileManager.defaultManager;
            NSString *cur = readText(pointer);
            if (cur.length && ![cur containsString:@"/"] && ![cur hasPrefix:@"."] &&
                [fm isExecutableFileAtPath:join(join(builds, cur), @"backplane-gpui")]) {
                if (!newer(tag, cur)) return YES;
                for (NSString *line in [readText(join(prefix, @"BAD")) componentsSeparatedByString:@"\n"])
                    if ([[line componentsSeparatedByString:@"\t"].firstObject isEqual:tag]) return YES;
            }
            if (![fm fileExistsAtPath:build] && !replace(build, ^BOOL(NSString *tmp) {
                return [fm copyItemAtPath:join(resources, @"build") toPath:tmp error:nil];
            })) return NO;
            if (![fm isExecutableFileAtPath:join(build, @"backplane-gpui")]) return NO;
            NSString *owner = readJSON(join(hub, @"guard/launch.json"))[@"builds"];
            BOOL ours = [owner isKindOfClass:NSString.class] && locked(join(hub, @"guard/lock")) &&
                [owner.stringByResolvingSymlinksInPath isEqual:prefix.stringByResolvingSymlinksInPath];
            if (!ours && locked(join(prefix, @".guard.lock"))) return YES;
            if (!commands(home, prefix, build)) return NO;
            if (!ours) return [[tag stringByAppendingString:@"\n"] writeToFile:pointer atomically:YES encoding:NSUTF8StringEncoding error:nil];
            close(state);
            state = -1;
            handoff(hub, prefix, tag);
            return YES;
        } @finally {
            if (state >= 0) close(state);
            close(install);
        }
    }
}
