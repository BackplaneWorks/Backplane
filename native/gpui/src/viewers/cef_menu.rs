use super::*;
use crate::viewers::browser_menu::{Hit, MenuAction};

const FIRST: i32 = 26_500; // CEF MENU_ID_USER_FIRST..MENU_ID_USER_LAST
fn hit(p: &ContextMenuParams) -> Hit {
    Hit {
        link: CefString::from(&p.link_url()).to_string(),
        image: if p.media_type() == ContextMenuMediaType::IMAGE {
            CefString::from(&p.source_url()).to_string()
        } else {
            String::new()
        },
        page: CefString::from(&p.page_url()).to_string(),
        selection: CefString::from(&p.selection_text()).to_string(),
        editable: p.is_editable() != 0,
    }
}

pub struct Popup {
    pub x: i32,
    pub y: i32,
    pub labels: Vec<String>,
    cb: Option<RunContextMenuCallback>,
}
impl Popup {
    pub fn choose(mut self, index: usize) {
        if let Some(cb) = self.cb.take() {
            cb.cont(FIRST + index as i32, EventFlags::default());
        }
    }
}
impl Drop for Popup {
    fn drop(&mut self) {
        if let Some(cb) = self.cb.take() {
            cb.cancel();
        }
    }
}
pub enum Request {
    Popup(Popup),
    Open(String),
    Clipboard(String),
    Image(Vec<u8>),
    Save(String),
    Page(String),
    /// sign in to the site of this page with the person's own browser (signin.rs)
    SignIn(String),
    Error(String),
}
impl Tab {
    fn request(&self, req: Request) {
        self.st.lock().unwrap().requests.push(req);
        let _ = self.wake.try_send(());
    }
    pub fn save_as(&self, url: String, path: PathBuf) {
        let u = CefString::from(url.as_str());
        let mut st = self.st.lock().unwrap();
        st.destinations.retain(|(_, _, at)| at.elapsed().as_secs() < 120);
        st.destinations.push((url, path, std::time::Instant::now()));
        drop(st);
        self.host(|h| h.start_download(Some(&u)));
    }
}
wrap_string_visitor! {
    struct SourceH { tab:Arc<Tab> }
    impl CefStringVisitor {
        fn visit(&self, value:Option<&CefString>) { self.tab.request(Request::Page(s(value))); }
    }
}
wrap_download_image_callback! {
    struct ImageH { tab:Arc<Tab> }
    impl DownloadImageCallback {
        fn on_download_image_finished(&self,_url:Option<&CefString>,_status:i32,image:Option<&mut Image>) {
            let mut w=0;
            let mut h=0;
            if let Some(data)=image.and_then(|im|im.as_png(1.,1,Some(&mut w),Some(&mut h))).filter(|p|p.size()>0 && p.size()<=64<<20) {
                let mut bytes=vec![0;data.size()];
                if data.data(Some(&mut bytes),0)==bytes.len(){
                    self.tab.request(Request::Image(bytes));
                    return
                }
            }
            self.tab.request(Request::Error(crate::i18n::trs("Could not copy image")));
        }
    }
}
wrap_context_menu_handler! {
    pub(super) struct MenuH { tab:Arc<Tab> }
    impl ContextMenuHandler {
        fn on_before_context_menu(&self, browser:Option<&mut Browser>,_frame:Option<&mut Frame_>,params:Option<&mut ContextMenuParams>,model:Option<&mut MenuModel>) {
            let (Some(b),Some(p),Some(menu))=(browser,params,model) else {return};
            menu.clear();
            for (i,(label,action)) in hit(p).items(true).into_iter().enumerate(){
                let id=FIRST+i as i32;
                if i>0 && matches!(action,MenuAction::Back|MenuAction::Inspect) { menu.add_separator(); }
                menu.add_item(id,Some(&CefString::from(label.replace('&',"&&").as_str())));
                match action {
                    MenuAction::Back=>{menu.set_enabled(id,b.can_go_back());}
                    MenuAction::Forward=>{menu.set_enabled(id,b.can_go_forward());}
                    _=>{}
                }
            }
        }
        fn run_context_menu(&self,_b:Option<&mut Browser>,_f:Option<&mut Frame_>,params:Option<&mut ContextMenuParams>,_model:Option<&mut MenuModel>,callback:Option<&mut RunContextMenuCallback>)->i32 {
            if self.tab.windowed() { return 0 }
            let (Some(p),Some(cb))=(params,callback) else { return 0 };
            self.tab.request(Request::Popup(Popup{x:p.xcoord(),y:p.ycoord(),
                labels:hit(p).items(true).into_iter().map(|(label,_)|label).collect(),cb:Some(cb.clone())}));
            1
        }
        fn on_context_menu_command(&self,browser:Option<&mut Browser>,frame:Option<&mut Frame_>,params:Option<&mut ContextMenuParams>,id:i32,_flags:EventFlags)->i32 {
            let (Some(b),Some(f),Some(p))=(browser,frame,params) else {return 0};
            let Some((_,action))=hit(p).items(true).into_iter().nth((id-FIRST) as usize) else {return 0};
            match action {
                MenuAction::Back=>b.go_back(),MenuAction::Forward=>b.go_forward(),MenuAction::Reload=>b.reload(),
                MenuAction::Cut=>f.cut(),MenuAction::Copy=>f.copy(),MenuAction::Paste=>f.paste(),MenuAction::SelectAll=>f.select_all(),
                MenuAction::CopyText(text)=>self.tab.request(Request::Clipboard(text)),
                MenuAction::Open(url)|MenuAction::Search(url)=>self.tab.request(Request::Open(url)),
                MenuAction::SignIn(url)=>self.tab.request(Request::SignIn(url)),
                MenuAction::Save(url)=>self.tab.request(Request::Save(url)),
                MenuAction::SavePage=>if let Some(main)=b.main_frame(){ main.source(Some(&mut SourceH::new(self.tab.clone()))); },
                MenuAction::CopyImage(url)=>if let Some(h)=b.host(){
                    h.download_image(Some(&CefString::from(url.as_str())),0,0,0,Some(&mut ImageH::new(self.tab.clone())));
                },
                MenuAction::Inspect=>if let Some(h)=b.host(){
                    let wi=WindowInfo { bounds:Rect{x:100,y:100,width:1100,height:760},runtime_style:RuntimeStyle::ALLOY,..Default::default() };
                    h.show_dev_tools(Some(&wi),None,Some(&BrowserSettings::default()),Some(&Point{x:p.xcoord(),y:p.ycoord()}));
                },
            }
            1
        }
    }
}
