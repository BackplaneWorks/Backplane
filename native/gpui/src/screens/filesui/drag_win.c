#define COBJMACROS
#include <windows.h>
#include <ole2.h>
#include <shlobj.h>
#include <shobjidl.h>
#include <shlguid.h>

// The Shell creates the native file data object, including CF_HDROP, and
// supplies its default IDropSource for the duration of the mouse gesture.
HRESULT bp_files_drag_win(HWND window, const WCHAR *path) {
    IShellItem *item = NULL;
    IDataObject *data = NULL;
    DWORD effect = DROPEFFECT_NONE;
    HRESULT hr = OleInitialize(NULL);
    if (FAILED(hr)) return hr;
    hr = SHCreateItemFromParsingName(path, NULL, &IID_IShellItem, (void **)&item);
    if (SUCCEEDED(hr)) {
        hr = IShellItem_BindToHandler(item, NULL, &BHID_DataObject, &IID_IDataObject, (void **)&data);
        if (SUCCEEDED(hr)) {
            hr = SHDoDragDrop(window, data, NULL, DROPEFFECT_COPY, &effect);
            IDataObject_Release(data);
        }
        IShellItem_Release(item);
    }
    OleUninitialize();
    return hr;
}
