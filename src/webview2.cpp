#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <wrl.h>
#include <webview2.h>
#include <memory>
#include <string>

using Microsoft::WRL::Callback;
using Microsoft::WRL::ComPtr;

struct WebTab {
    ComPtr<ICoreWebView2Controller> controller;
    ComPtr<ICoreWebView2> web;
    std::wstring initial_url;
    HRESULT status = S_FALSE;
    bool focused = false;

    ~WebTab() {
        if (controller) controller->Close();
    }
};

using OwnedTab = std::shared_ptr<WebTab>;

static bool web_address(PCWSTR uri) {
    return uri && (_wcsnicmp(uri, L"https://", 8) == 0 || _wcsnicmp(uri, L"http://", 7) == 0);
}

static HRESULT prepare(const OwnedTab& tab, ICoreWebView2Controller* controller) {
    tab->controller = controller;
    HRESULT result = controller->put_IsVisible(FALSE);
    if (FAILED(result)) return result;
    result = controller->get_CoreWebView2(&tab->web);
    if (FAILED(result)) return result;
    ComPtr<ICoreWebView2Settings> settings;
    result = tab->web->get_Settings(&settings);
    if (FAILED(result)) return result;
    result = settings->put_IsWebMessageEnabled(FALSE);
    if (FAILED(result)) return result;
    result = settings->put_AreHostObjectsAllowed(FALSE);
    if (FAILED(result)) return result;
    result = settings->put_AreDevToolsEnabled(TRUE);
    if (FAILED(result)) return result;

    auto navigation = Callback<ICoreWebView2NavigationStartingEventHandler>(
        [](ICoreWebView2*, ICoreWebView2NavigationStartingEventArgs* args) -> HRESULT {
            PWSTR uri = nullptr;
            args->get_Uri(&uri);
            bool allowed = web_address(uri) || (uri && wcscmp(uri, L"about:blank") == 0);
            CoTaskMemFree(uri);
            return allowed ? S_OK : args->put_Cancel(TRUE);
        });
    EventRegistrationToken token{};
    result = tab->web->add_NavigationStarting(navigation.Get(), &token);
    if (FAILED(result)) return result;
    result = tab->web->add_NewWindowRequested(Callback<ICoreWebView2NewWindowRequestedEventHandler>(
        [](ICoreWebView2* sender, ICoreWebView2NewWindowRequestedEventArgs* args) -> HRESULT {
            args->put_Handled(TRUE);
            PWSTR uri = nullptr;
            args->get_Uri(&uri);
            if (web_address(uri)) sender->Navigate(uri);
            CoTaskMemFree(uri);
            return S_OK;
        }).Get(), &token);
    if (FAILED(result)) return result;
    result = tab->web->add_PermissionRequested(Callback<ICoreWebView2PermissionRequestedEventHandler>(
        [](ICoreWebView2*, ICoreWebView2PermissionRequestedEventArgs* args) -> HRESULT {
            return args->put_State(COREWEBVIEW2_PERMISSION_STATE_DENY);
        }).Get(), &token);
    if (FAILED(result)) return result;
    std::weak_ptr<WebTab> weak = tab;
    controller->add_GotFocus(Callback<ICoreWebView2FocusChangedEventHandler>(
        [weak](ICoreWebView2Controller*, IUnknown*) -> HRESULT {
            if (auto tab = weak.lock()) tab->focused = true;
            return S_OK;
        }).Get(), &token);
    return tab->web->Navigate(tab->initial_url.c_str());
}

extern "C" {
void* nfm_web_create(HWND parent, PCWSTR profile, PCWSTR url) {
    auto tab = std::make_shared<WebTab>();
    tab->initial_url = url;
    std::weak_ptr<WebTab> weak = tab;
    HRESULT started = CreateCoreWebView2EnvironmentWithOptions(nullptr, profile, nullptr,
        Callback<ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler>(
            [weak, parent](HRESULT result, ICoreWebView2Environment* environment) -> HRESULT {
                auto tab = weak.lock();
                if (!tab) return S_OK;
                if (FAILED(result) || !environment) {
                    tab->status = FAILED(result) ? result : E_FAIL;
                    return S_OK;
                }
                HRESULT created = environment->CreateCoreWebView2Controller(parent,
                    Callback<ICoreWebView2CreateCoreWebView2ControllerCompletedHandler>(
                        [weak](HRESULT result, ICoreWebView2Controller* controller) -> HRESULT {
                            if (auto tab = weak.lock()) {
                                tab->status = FAILED(result) ? result : controller ? prepare(tab, controller) : E_FAIL;
                            } else if (controller) {
                                controller->Close();
                            }
                            return S_OK;
                        }).Get());
                if (FAILED(created)) tab->status = created;
                return S_OK;
            }).Get());
    if (FAILED(started)) tab->status = started;
    return new OwnedTab(std::move(tab));
}

void nfm_web_destroy(OwnedTab* tab) { delete tab; }
HRESULT nfm_web_status(OwnedTab* tab) { return (*tab)->status; }

void nfm_web_place(OwnedTab* tab, const RECT* bounds) {
    if (auto& controller = (*tab)->controller; controller && (*tab)->status == S_OK) {
        if (bounds) {
            RECT current{};
            if (FAILED(controller->get_Bounds(&current)) || !EqualRect(&current, bounds)) {
                controller->put_Bounds(*bounds);
            }
            controller->NotifyParentWindowPositionChanged();
        }
        BOOL visible = FALSE;
        if (SUCCEEDED(controller->get_IsVisible(&visible)) && (visible != FALSE) != (bounds != nullptr)) {
            controller->put_IsVisible(bounds != nullptr);
        }
    }
}

BOOL nfm_web_take_focus(OwnedTab* tab) {
    const bool focused = (*tab)->focused;
    (*tab)->focused = false;
    return focused;
}

HRESULT nfm_web_navigate(OwnedTab* tab, PCWSTR url) {
    // Önizleme paneli kapatıldığında medya oynatmayı durdurmak için about:blank navigasyonuna da izin verilir.
    if (!web_address(url) && (!url || wcscmp(url, L"about:blank") != 0)) return E_INVALIDARG;
    if ((*tab)->status == S_FALSE) {
        (*tab)->initial_url = url;
        return S_OK;
    }
    return (*tab)->web ? (*tab)->web->Navigate(url) : E_FAIL;
}

PWSTR nfm_web_info(OwnedTab* tab, BOOL title) {
    PWSTR value = nullptr;
    if (auto& web = (*tab)->web) {
        if (title) web->get_DocumentTitle(&value);
        else web->get_Source(&value);
    }
    return value;
}

BOOL nfm_web_can_go(OwnedTab* tab, BOOL forward) {
    BOOL result = FALSE;
    if (auto& web = (*tab)->web) {
        if (forward) web->get_CanGoForward(&result);
        else web->get_CanGoBack(&result);
    }
    return result;
}

HRESULT nfm_web_emulate_device(OwnedTab* tab, PCWSTR metrics, BOOL touch) {
    auto& view = **tab;
    if (!view.web || view.status != S_OK) return E_PENDING;
    auto completed = Callback<ICoreWebView2CallDevToolsProtocolMethodCompletedHandler>(
        [](HRESULT, PCWSTR) -> HRESULT { return S_OK; });
    HRESULT result = view.web->CallDevToolsProtocolMethod(
        metrics ? L"Emulation.setDeviceMetricsOverride" : L"Emulation.clearDeviceMetricsOverride",
        metrics ? metrics : L"{}", completed.Get());
    if (FAILED(result)) return result;
    return view.web->CallDevToolsProtocolMethod(L"Emulation.setTouchEmulationEnabled",
        touch ? LR"({"enabled":true,"maxTouchPoints":5})" : LR"({"enabled":false})", completed.Get());
}

HRESULT nfm_web_open_devtools(OwnedTab* tab) {
    auto& view = **tab;
    return view.web && view.status == S_OK ? view.web->OpenDevToolsWindow() : E_PENDING;
}

void nfm_web_go(OwnedTab* tab, int direction) {
    if (auto& web = (*tab)->web) {
        if (direction < 0) web->GoBack();
        else if (direction > 0) web->GoForward();
        else web->Reload();
    }
}

// WebView2 denetleyicisine programatik klavye ve fare odağı verir.
HRESULT nfm_web_focus(OwnedTab* tab) {
    if (auto& controller = (*tab)->controller; controller && (*tab)->status == S_OK) {
        return controller->MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
    }
    return E_FAIL;
}

// CDP Input.dispatchDragEvent yöntemiyle dosya sürükleme ve bırakma olaylarını sayfaya iletir.
HRESULT nfm_web_dispatch_drag(OwnedTab* tab, PCWSTR params_json) {
    if (!params_json) return E_INVALIDARG;
    auto& web = (*tab)->web;
    if (!web || (*tab)->status != S_OK) return E_FAIL;
    return web->CallDevToolsProtocolMethod(
        L"Input.dispatchDragEvent",
        params_json,
        Callback<ICoreWebView2CallDevToolsProtocolMethodCompletedHandler>(
            [](HRESULT, PCWSTR) -> HRESULT { return S_OK; }).Get());
}
}
