//! Static PHP configurators and legacy Definition/Reference objects.
use super::*;
use route_config::php::{self as syntax, Expr, Stmt, E};
#[derive(Clone)]
enum Runtime {
    Data(ConfigValue),
    Object(Object),
    Closure(Vec<(String, String)>, Vec<Stmt>),
    Unknown,
}
#[derive(Clone)]
enum Object {
    Container,
    Services(usize),
    Defaults(usize),
    Rule(usize, usize),
    Definition(usize),
    Parameters,
    Reference(String, bool),
}
struct Context {
    defaults: Definition,
    rules: Vec<(String, Definition)>,
}
struct Eval<'a> {
    path: &'a Path,
    text: &'a str,
    env: &'a str,
    namespace: String,
    aliases: BTreeMap<String, String>,
    vars: BTreeMap<String, Runtime>,
    contexts: Vec<Context>,
    items: Vec<Item>,
    model: &'a mut ContainerModel,
    steps: usize,
}
impl Eval<'_> {
    fn unknown(&mut self) -> Runtime {
        self.model.incomplete = true;
        Runtime::Unknown
    }
    fn data(&mut self, expr: &Expr) -> ConfigValue {
        match self.eval(expr) {
            Runtime::Data(v) => v,
            Runtime::Object(Object::Reference(id, optional)) => {
                ConfigValue::Reference { id, optional }
            }
            Runtime::Object(Object::Definition(at)) => {
                if let Item::Definition(d) = &self.items[at] {
                    ConfigValue::Reference {
                        id: d.service.id.clone(),
                        optional: false,
                    }
                } else {
                    ConfigValue::Unknown
                }
            }
            _ => {
                self.model.incomplete = true;
                ConfigValue::Unknown
            }
        }
    }
    fn args(&mut self, args: &[(Option<String>, Expr)]) -> Vec<(Option<String>, ConfigValue)> {
        args.iter()
            .map(|(k, v)| (k.clone(), self.data(v)))
            .collect()
    }
    fn definition(&mut self, mut d: Definition, at: usize) -> Runtime {
        d.service.location = Some(location(
            self.path,
            self.text[..at.min(self.text.len())]
                .bytes()
                .filter(|b| *b == b'\n')
                .count()
                + 1,
        ));
        let index = self.items.len();
        self.items.push(Item::Definition(d));
        Runtime::Object(Object::Definition(index))
    }
    fn defaults(&self, ctx: usize, id: &str, class: &str) -> Definition {
        let mut defaults = self.contexts[ctx].defaults.clone();
        if let Some(metadata) = self.model.classes.get(class) {
            for (interface, rule) in &self.contexts[ctx].rules {
                if metadata.interfaces.contains(interface)
                    || self.model.all_interfaces(class).contains(interface)
                {
                    defaults.service.tags.extend(rule.service.tags.clone());
                    defaults.binds.extend(rule.binds.clone());
                    defaults.autowire |= rule.autowire;
                    defaults.autoconfigure |= rule.autoconfigure;
                }
            }
        }
        defaults.service.id = id.into();
        defaults.service.class = class.into();
        defaults.known_class = !class.is_empty();
        defaults
    }
    fn eval(&mut self, expr: &Expr) -> Runtime {
        self.steps += 1;
        if self.steps > 100000 {
            return self.unknown();
        }
        match &expr.kind {
   E::Var(name)=>self.vars.get(name).cloned().unwrap_or(Runtime::Unknown),E::Closure(params,body)=>Runtime::Closure(params.clone(),body.clone()),
   E::Array(pairs)=>Runtime::Data(ConfigValue::Array(pairs.iter().map(|(k,v)|{let key=k.as_ref().and_then(|k|self.data(k).string().map(str::to_string));(key,self.data(v))}).collect())),
   E::Equal(a,b,equal)=>{let a=self.data(a);let b=self.data(b);if matches!(a,ConfigValue::Unknown)||matches!(b,ConfigValue::Unknown){self.unknown()}else{Runtime::Data(ConfigValue::Literal(((a==b)==*equal).to_string()))}},
   E::Static(name,member,args) if member=="config"&&matches!(classes::resolve(name,&self.namespace,&self.aliases).as_str(),"Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\App"|"Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\AppReference")=>{let value=args.first().map(|(_,v)|self.data(v)).unwrap_or_default();self.items.extend(configurations(self.path,&value,1,self.env,self.model));Runtime::Data(ConfigValue::Null)},
   E::Call(callee,args)=>{let name=if let E::Name(raw)=&callee.kind{let Some(name)=classes::function_name(raw,&self.namespace,&self.aliases)else{return self.unknown();};name}else{return self.unknown();};if name=="inline_service"{let args=self.args(args);let class=arg(&args,0,"class").and_then(ConfigValue::string).unwrap_or("").to_string();let id=format!(".rustphp_inline_{}",expr.at);return self.definition(Definition{service:Service{id,class:class.clone(),..Default::default()},known_class:!class.is_empty(),..Default::default()},expr.at);}let value=classes::data(expr,self.path,&self.namespace,&self.aliases);if matches!(value,ConfigValue::Unknown){self.unknown()}else{Runtime::Data(value)}},
   E::New(name,args)=>{let name=classes::resolve(name,&self.namespace,&self.aliases);let args=self.args(args);match name.as_str(){"Symfony\\Component\\DependencyInjection\\Reference"=>if let Some(id)=arg(&args,0,"id").and_then(ConfigValue::string){Runtime::Object(Object::Reference(id.into(),false))}else{self.unknown()},"Symfony\\Component\\DependencyInjection\\Definition"=>{let class=arg(&args,0,"class").and_then(ConfigValue::string).unwrap_or("").to_string();let arguments=arg(&args,1,"arguments").and_then(|v|if let ConfigValue::Array(args)=v{Some(args.clone())}else{None}).unwrap_or_default();self.definition(Definition{service:Service{id:format!(".rustphp_inline_{}",expr.at),class:class.clone(),..Default::default()},known_class:!class.is_empty(),arguments,..Default::default()},expr.at)},"Symfony\\Component\\DependencyInjection\\ChildDefinition"=>self.definition(Definition{service:Service{id:format!(".rustphp_inline_{}",expr.at),..Default::default()},parent:arg(&args,0,"parent").and_then(ConfigValue::string).map(str::to_string),..Default::default()},expr.at),_=>self.unknown()}},
   E::Member(receiver,method,args)=>{let receiver=self.eval(receiver);let Runtime::Object(object)=receiver else{return self.unknown();};
    if method=="env" {return Runtime::Data(ConfigValue::Literal(self.env.into()));}
    if matches!(object,Object::Container)&&method=="services"{let index=self.contexts.len();self.contexts.push(Context{defaults:Definition::default(),rules:Vec::new()});return Runtime::Object(Object::Services(index));}
    if matches!(object,Object::Container)&&method=="parameters"{return Runtime::Object(Object::Parameters);}
    if matches!(object,Object::Container)&&method=="import"{let args=self.args(args);if let Some(resource)=arg(&args,0,"resource").and_then(ConfigValue::string){self.items.push(Item::Import{resource:resource.into(),ty:arg(&args,1,"type").and_then(ConfigValue::string).unwrap_or("").into(),optional:arg(&args,2,"ignoreErrors").and_then(ConfigValue::boolean).unwrap_or(false),exclude:arg(&args,3,"exclude").map(ConfigValue::list).unwrap_or_default()});}else{self.model.incomplete=true;}return Runtime::Object(object);}
    if matches!(object,Object::Container)&&method=="extension"{self.model.problem("DI container extension/CompilerPass registrations are runtime-only".into());return Runtime::Object(object);}
    if matches!(object,Object::Container)&&method=="setDefinition"{let id=args.first().map(|(_,v)|self.data(v));let definition=args.get(1).map(|(_,v)|self.eval(v));if let (Some(ConfigValue::Literal(id)),Some(Runtime::Object(Object::Definition(at))))=(id,definition){if let Item::Definition(d)=&mut self.items[at]{d.service.id=id;}return Runtime::Object(Object::Definition(at));}return self.unknown();}
    let values=self.args(args);
    if matches!(object,Object::Parameters)&&method=="set"||matches!(object,Object::Container)&&method=="setParameter" {if let Some(name)=arg(&values,0,"name").and_then(ConfigValue::string){self.items.push(Item::Parameter(name.into(),arg(&values,1,"value").cloned().unwrap_or_default(),location(self.path,self.text[..expr.at].bytes().filter(|b|*b==b'\n').count()+1)));}else{self.model.incomplete=true;}return Runtime::Object(object);}
    let context=match object{Object::Services(ctx)|Object::Defaults(ctx)|Object::Rule(ctx,_)=>Some(ctx),Object::Container=>Some(0),_=>None};
    if let Some(ctx)=context {
     if method=="defaults"{self.contexts[ctx].defaults=Definition::default();return Runtime::Object(Object::Defaults(ctx));}
     if method=="instanceof"{let Some(interface)=arg(&values,0,"fqcn").and_then(ConfigValue::string)else{return self.unknown();};let at=self.contexts[ctx].rules.len();self.contexts[ctx].rules.push((interface.into(),Definition::default()));return Runtime::Object(Object::Rule(ctx,at));}
     if matches!(method.as_str(),"set"|"register") {let Some(id)=arg(&values,0,"id").and_then(ConfigValue::string)else{return self.unknown();};let class=arg(&values,1,"class").and_then(ConfigValue::string).map(str::to_string).unwrap_or_else(||if id.contains('\\'){id.into()}else{String::new()});let d=self.defaults(ctx,id,&class);return self.definition(d,expr.at);}
     if matches!(method.as_str(),"alias"|"setAlias"){let Some(id)=arg(&values,0,"id").and_then(ConfigValue::string)else{return self.unknown();};let target=arg(&values,1,"referencedId").or_else(||arg(&values,1,"alias")).and_then(ConfigValue::string);let Some(target)=target else{return self.unknown();};let mut d=self.defaults(ctx,id,"");d.service.alias=target.into();return self.definition(d,expr.at);}
     if method=="load"{let Some(namespace)=arg(&values,0,"namespace").and_then(ConfigValue::string)else{return self.unknown();};let Some(resource)=arg(&values,1,"resource").and_then(ConfigValue::string)else{return self.unknown();};let defaults=self.defaults(ctx,namespace,"");let at=self.items.len();self.items.push(Item::Prototype{namespace:namespace.into(),resource:resource.into(),exclude:Vec::new(),defaults,location:location(self.path,self.text[..expr.at].bytes().filter(|b|*b==b'\n').count()+1)});return Runtime::Object(Object::Definition(at));}
     if method=="remove"{if let Some(id)=arg(&values,0,"id").and_then(ConfigValue::string){self.items.push(Item::Remove(id.into()));}return Runtime::Object(object);}
    }
    if let Object::Reference(id,optional)=object {return if matches!(method.as_str(),"ignoreOnInvalid"|"nullOnInvalid"){Runtime::Object(Object::Reference(id,true))}else{self.model.incomplete=true;Runtime::Object(Object::Reference(id,optional))};}
    if method=="exclude" {if let Object::Definition(index)=&object {if let Item::Prototype{exclude,..}=&mut self.items[*index]{*exclude=values.first().map(|(_,v)|v.list()).unwrap_or_default();return Runtime::Object(object);}}}
    let target=match &object{Object::Defaults(ctx)=>Some(&mut self.contexts[*ctx].defaults),Object::Rule(ctx,index)=>Some(&mut self.contexts[*ctx].rules[*index].1),Object::Definition(index)=>match &mut self.items[*index]{Item::Definition(d)|Item::Prototype{defaults:d,..}=>Some(d),_=>None},_=>None};
    if let Some(d)=target {let key=match method.as_str(){"autowire"|"setAutowired"=>Some("autowire"),"autoconfigure"|"setAutoconfigured"=>Some("autoconfigure"),"public"|"private"|"setPublic"=>Some("public"),"lazy"|"setLazy"=>Some("lazy"),"factory"|"setFactory"=>Some("factory"),_=>None};if let Some(key)=key{d.provided.insert(key.into());}let first=values.first().map(|(_,v)|v.clone()).unwrap_or_default();match method.as_str(){"autowire"|"autoconfigure"|"public"|"private"|"abstract"|"synthetic"|"lazy"|"setAutowired"|"setAutoconfigured"|"setPublic"|"setAbstract"|"setSynthetic"|"setLazy"=>{let value=first.boolean().unwrap_or(true);match method.as_str(){"autowire"|"setAutowired"=>d.autowire=value,"autoconfigure"|"setAutoconfigured"=>d.autoconfigure=value,"public"|"setPublic"=>d.service.public=value,"private"=>d.service.public=false,"abstract"|"setAbstract"=>d.abstract_=value,"synthetic"|"setSynthetic"=>d.synthetic=value,_=>d.lazy=value}},"class"|"setClass"=>{d.service.class=first.string().unwrap_or("").into();d.known_class= !d.service.class.is_empty();},"parent"=>d.parent=first.string().map(str::to_string),"bind"=>{if let Some(name)=first.string(){d.binds.insert(name.into(),arg(&values,1,"value").cloned().unwrap_or_default());}},"arg"|"setArgument"=>if let Some(name)=first.string(){d.arguments.retain(|(key,_)|key.as_deref()!=Some(name));d.arguments.push((Some(name.into()),arg(&values,1,"value").cloned().unwrap_or_default()));},"args"|"setArguments"=>if let ConfigValue::Array(args)=first{d.arguments=args;},"addArgument"=>d.arguments.push((None,first)),"property"|"setProperty"=>if let Some(name)=first.string(){d.properties.insert(name.into(),arg(&values,1,"value").cloned().unwrap_or_default());},"call"|"addMethodCall"=>if let Some(name)=first.string(){let args=arg(&values,1,"arguments").and_then(|v|if let ConfigValue::Array(args)=v{Some(args.clone())}else{None}).unwrap_or_default();d.calls.push((name.into(),args));},"tag"|"addTag"=>if let Some(tag)=first.string(){if !d.service.tags.iter().any(|t|t==tag){d.service.tags.push(tag.into());}},"decorate"|"setDecoratedService"=>{d.decorated=first.string().map(str::to_string);d.inner=arg(&values,1,"renamedId").and_then(ConfigValue::string).map(str::to_string);d.priority=arg(&values,2,"priority").and_then(ConfigValue::string).and_then(|s|s.parse().ok()).unwrap_or(0);},"factory"|"setFactory"=>d.factory=first,"deprecate"|"setDeprecated"|"share"|"setShared"|"configurator"|"setConfigurator"=>{},_=>self.model.incomplete=true}return Runtime::Object(object);}
    self.unknown()
   }
   _=>{let value=classes::data(expr,self.path,&self.namespace,&self.aliases);if matches!(value,ConfigValue::Unknown){self.unknown()}else{Runtime::Data(value)}}
  }
    }
    fn statements(&mut self, statements: &[Stmt]) -> Option<Runtime> {
        for statement in statements {
            match statement {
                Stmt::Assign(name, expr) => {
                    let value = self.eval(expr);
                    self.vars.insert(name.clone(), value);
                }
                Stmt::Expr(expr) => {
                    self.eval(expr);
                }
                Stmt::Return(expr) => return Some(self.eval(expr)),
                Stmt::If(expr, yes, no) => {
                    let value = self.data(expr);
                    let body = match value.boolean() {
                        Some(true) => yes,
                        Some(false) => no,
                        None => {
                            self.model.incomplete = true;
                            continue;
                        }
                    };
                    if let Some(value) = self.statements(body) {
                        return Some(value);
                    }
                }
                Stmt::Unknown => self.model.incomplete = true,
            }
        }
        None
    }
}
fn arg<'a>(
    args: &'a [(Option<String>, ConfigValue)],
    index: usize,
    name: &str,
) -> Option<&'a ConfigValue> {
    args.iter()
        .find(|(key, _)| key.as_deref() == Some(name))
        .map(|(_, v)| v)
        .or_else(|| {
            args.get(index)
                .filter(|(key, _)| key.is_none())
                .map(|(_, v)| v)
        })
}
pub(super) fn parse(path: &Path, text: &str, env: &str, model: &mut ContainerModel) -> Vec<Item> {
    let (script, incomplete) = syntax::script(text);
    model.incomplete |= incomplete;
    let (namespace, aliases) = syntax::names(text);
    let mut eval = Eval {
        path,
        text,
        env,
        namespace,
        aliases,
        vars: BTreeMap::new(),
        contexts: vec![Context {
            defaults: Definition::default(),
            rules: Vec::new(),
        }],
        items: Vec::new(),
        model,
        steps: 0,
    };
    for name in ["$container", "$loader", "$this"] {
        eval.vars
            .insert(name.into(), Runtime::Object(Object::Container));
    }
    let returned = eval.statements(&script);
    match returned {
        Some(Runtime::Closure(params, body)) => {
            for (name, _) in params {
                eval.vars.insert(name, Runtime::Object(Object::Container));
            }
            eval.statements(&body);
        }
        Some(Runtime::Data(value @ ConfigValue::Array(_))) => eval
            .items
            .extend(configurations(path, &value, 1, env, eval.model)),
        _ => {}
    }
    eval.items
}
