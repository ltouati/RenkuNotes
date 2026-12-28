// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#include <Message.h>
#include <MimeType.h>
#include <TypeConstants.h>
#include <stdio.h>

static bool add_attr_info(BMessage& info, const char* name, const char* public_name,
                          int32 width) {
    return info.AddString("attr:name", name) == B_OK
        && info.AddString("attr:public_name", public_name) == B_OK
        && info.AddInt32("attr:type", B_STRING_TYPE) == B_OK
        && info.AddBool("attr:viewable", true) == B_OK
        && info.AddBool("attr:editable", false) == B_OK
        && info.AddInt32("attr:width", width) == B_OK
        && info.AddInt32("attr:alignment", 0) == B_OK
        && info.AddBool("attr:extra", false) == B_OK;
}

int main() {
    // Register Notes as preferred app for text/markdown (.md / .markdown) ONLY,
    // without BApplication (BMimeType talks directly to registrar) and without
    // overriding an existing user-chosen preferred app.
    BMimeType mime("text/markdown");
    if (mime.InitCheck() != B_OK)
        return 1;

    if (!mime.IsInstalled()) {
        if (mime.Install() != B_OK)
            return 1;
        (void)mime.SetShortDescription("Markdown Document");
        (void)mime.SetLongDescription("Markdown Note / Document");
    }

    BMessage existingExts;
    const char* extStr = NULL;
    if (mime.GetFileExtensions(&existingExts) != B_OK
        || existingExts.FindString("extensions", &extStr) != B_OK) {
        BMessage exts;
        if (exts.AddString("extensions", "md") == B_OK
            && exts.AddString("extensions", "markdown") == B_OK) {
            (void)mime.SetFileExtensions(&exts);
        }
    }

    BMessage existingAttrs;
    const char* attrName = NULL;
    if (mime.GetAttrInfo(&existingAttrs) != B_OK
        || existingAttrs.FindString("attr:name", &attrName) != B_OK) {
        BMessage attrs;
        if (add_attr_info(attrs, "NOTE:title", "Title", 200)
            && add_attr_info(attrs, "NOTE:tags", "Tags", 140)
            && add_attr_info(attrs, "NOTE:pinned", "Pinned", 60)) {
            (void)mime.SetAttrInfo(&attrs);
        }
    }

    char currentPreferred[B_MIME_TYPE_LENGTH] = { 0 };
    if (mime.GetPreferredApp(currentPreferred) != B_OK || currentPreferred[0] == '\0') {
        if (mime.SetPreferredApp("application/x-vnd.RenkuOS-Notes") != B_OK)
            return 1;
        printf("[OK] Registered Notes as preferred app for text/markdown (.md)\n");
    }
    return 0;
}
