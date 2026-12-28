// Windows shell services for the local console. All pointers passed back
// to Rust are borrowed only for the duration of the call.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <shlobj.h>
#include <shobjidl.h>
#include <wrl/client.h>
#include <appmodel.h>
#include <shellapi.h>
#include <memory>
#include <new>

using Microsoft::WRL::ComPtr;
using Accept = void (*)(void*, const wchar_t*, size_t);

extern "C" HRESULT sm_downloads(void* paths, Accept accept) {
    PWSTR dir = nullptr;
    HRESULT hr = SHGetKnownFolderPath(FOLDERID_Downloads, KF_FLAG_DONT_VERIFY, nullptr, &dir);
    if (SUCCEEDED(hr)) accept(paths, dir, wcslen(dir));
    CoTaskMemFree(dir);
    return hr;
}

extern "C" int sm_packaged() {
    UINT32 length = 0;
    return GetCurrentPackageFullName(&length, nullptr) == ERROR_INSUFFICIENT_BUFFER;
}

// Only actual redirected files/pipes are input. NUL and detached consoles
// must not be treated as an image stream.
extern "C" int sm_redirected_input() {
    const DWORD kind = GetFileType(GetStdHandle(STD_INPUT_HANDLE));
    return kind == FILE_TYPE_DISK || kind == FILE_TYPE_PIPE;
}

static HRESULT pick(int mode, const wchar_t* title, void* paths, Accept accept) {
    ComPtr<IFileOpenDialog> dialog;
    HRESULT hr = CoCreateInstance(CLSID_FileOpenDialog, nullptr, CLSCTX_INPROC_SERVER,
                                  IID_PPV_ARGS(&dialog));
    if (FAILED(hr)) return hr;
    DWORD opts;
    if (FAILED(hr = dialog->GetOptions(&opts))) return hr;
    opts |= FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_PATHMUSTEXIST |
            FOS_FILEMUSTEXIST | FOS_DONTADDTORECENT;
    if (mode != 0) opts |= FOS_PICKFOLDERS;
    if (mode == 2) {
        opts &= ~FOS_ALLOWMULTISELECT;
        if (FAILED(hr = dialog->SetTitle(title))) return hr;
    } else {
        opts |= FOS_ALLOWMULTISELECT;
    }
    if (FAILED(hr = dialog->SetOptions(opts))) return hr;
    HWND wnd = GetConsoleWindow();
    hr = dialog->Show(IsWindowVisible(wnd) ? wnd : nullptr);
    if (hr == HRESULT_FROM_WIN32(ERROR_CANCELLED)) return S_FALSE;
    if (FAILED(hr)) return hr;
    ComPtr<IShellItemArray> items;
    if (FAILED(hr = dialog->GetResults(&items))) return hr;
    DWORD count;
    if (FAILED(hr = items->GetCount(&count))) return hr;
    for (DWORD i = 0; i < count; ++i) {
        ComPtr<IShellItem> item;
        if (FAILED(hr = items->GetItemAt(i, &item))) return hr;
        PWSTR name = nullptr;
        hr = item->GetDisplayName(SIGDN_FILESYSPATH, &name);
        if (SUCCEEDED(hr)) accept(paths, name, wcslen(name));
        CoTaskMemFree(name);
        if (FAILED(hr)) return hr;
    }
    return S_OK;
}

extern "C" HRESULT sm_pick(int mode, const wchar_t* title, void* paths, Accept accept) {
    HRESULT hr = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    if (FAILED(hr)) return hr;
    hr = pick(mode, title, paths, accept);
    CoUninitialize();
    return hr;
}

// Only a deliberate request from the source prompt can read a file list.
// Never inspect arbitrary text, change the clipboard or take ownership of HDROP.
extern "C" HRESULT sm_paste_files(void* paths, Accept accept) {
    // Explorer or another clipboard client can still hold the lock after Copy.
    for (unsigned attempt = 1; !OpenClipboard(nullptr); ++attempt) {
        if (attempt == 3) return HRESULT_FROM_WIN32(ERROR_BUSY);
        Sleep(15);
    }
    struct Close { ~Close() { CloseClipboard(); } } close;
    const auto drop = static_cast<HDROP>(GetClipboardData(CF_HDROP));
    if (!drop) return S_FALSE;
    const UINT count = DragQueryFileW(drop, 0xFFFFFFFF, nullptr, 0);
    for (UINT i = 0; i < count; ++i) {
        const UINT len = DragQueryFileW(drop, i, nullptr, 0);
        if (!len || len > 32767) return E_INVALIDARG;
        std::unique_ptr<wchar_t[]> path(new (std::nothrow) wchar_t[len + 1]);
        if (!path) return E_OUTOFMEMORY;
        if (DragQueryFileW(drop, i, path.get(), len + 1) != len) return E_FAIL;
        accept(paths, path.get(), len);
    }
    return S_OK;
}
