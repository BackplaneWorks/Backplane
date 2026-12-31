# Altium scripting reference (AD 26.11)

## Execution & DelphiScript quirks
Hub wraps scripts: leading `var`/`const`/`type` become globals, routines follow hub helpers, body runs in `try/except` (`error` returned; prior `Emit(S)` lines kept). Loops get deadline guard; open `PreProcess` groups auto-close.
- **`var` before `const`** (declarations after `const` fail: `"Typed constants aren't supported"`).
- Routines may declare local `var`. Avoid reserved names (`Register`). `Exit`/`Continue` work.
- No `and`/`or` short-circuiting: guard `nil` in its own `if`. Method on `nil` → `"Undeclared identifier: <method>"`.
- Never send uncompilable scripts (leaves an Error modal blocking later runs).
- Dirty check: use `SD.Modified <> False` (`if SD.Modified then` is false even when modified).

## Documents & projects
```pascal
Prj := GetWorkspace.DM_OpenProject(PrjPath, True);
Prj.DM_LogicalDocumentCount / DM_LogicalDocuments(I) // .DM_DocumentKind ('SCH','PCB','SCHLIB','PCBLIB','OUTPUTJOB'), .DM_FullPath
SD := Client.GetDocumentByPath(Path);                // nil if unloaded
SD := Client.OpenDocument('SCH', Path);              // background load ('PCB','SCHLIB','OUTPUTJOB')
Client.ShowDocument(SD);                             // bring to front (only when required)
SD.Modified <> False; SD.DoFileSave('');             // '' = native format
SD.Modified := False; Client.CloseDocument(SD);      // drop edits (own docs only)
Sch := SchServer.GetSchDocumentByPath(Path);         // ISch_Document / ISch_Lib (must be loaded)
Board := PCBServer.GetPCBBoardByPath(Path);          // IPCB_Board (must be loaded)
Prj.DM_AddSourceDocument(Path);
```
Never target `DM_FocusedDocument`, `GetCurrentPCBBoard`, `GetCurrentSchDocument`, or `Client.CurrentView`.
**Save pitfall**: only `SD.DoFileSave('')` writes background docs; `DoFileSave(SD.Kind)`, `DoSafeChangeFileNameAndSave` (existing docs), and `WorkspaceManager:SaveObject` silently write nothing (first two clear `Modified`). Check the file's mtime after saving if in doubt.

## Compiled project (netlist & ERC)
```pascal
Prj.DM_Compile; Flat := Prj.DM_DocumentFlattened; // nil if compile failed
Flat.DM_NetCount / DM_Nets(I): .DM_NetName, .DM_PinCount, .DM_Pins(J): .DM_PhysicalPartDesignator, .DM_PinNumber
Flat.DM_ComponentCount / DM_Components(I): .DM_PhysicalDesignator, .DM_Footprint
Prj.DM_ViolationCount / DM_Violations(I): .DM_ErrorLevel (0 none,1 warn,2 err,3 fatal),
  .DM_ShortDescriptorString, .DM_DetailString, .DM_RelatedObjectCount, .DM_RelatedObjects(K):
  .DM_ObjectKindString, .DM_LongDescriptorString, .DM_OwnerDocumentName
```
Multichannel boards use physical designators (`C1_CH1`) vs sheet logical (`C1`).

## Schematic objects
Units: `MilsToCoord`/`CoordToMils` (`MMsToCoord`/`CoordToMMs`); `Point(X,Y)` → `TLocation`.
- Iterators: `Sch.SchIterator_Create` (`AddFilter_ObjectSet(MkSet(...))`, `FirstSchObject`/`NextSchObject`/`SchIterator_Destroy`); children via `Comp.SchIterator_Create` (`eParameter`/`eImplementation`/`ePin`).
- Kinds: `eSchComponent`, `eWire`, `eNetLabel`, `ePowerObject`, `ePort`, `eJunction`, `eNoERC`, `eParameter`, `eImplementation`, `ePin`, `eSheetSymbol`, `eSheetEntry`, `eBus`, `eLabel` (`ObjectId`, `GetState_DescriptionString`).
- Props: Component (`Designator.Text`, `Comment.Text`, `LibReference`, `SourceLibraryName`, `Location`, `Orientation` `eRotate0/90/180/270`, `MoveByXY`, `MoveToXY`, `RotateBy90`); Footprint (`eImplementation`, `ModelType='PCBLIB'`, `IsCurrent` → `ModelName`); Wire (`VerticesCount`, `Vertex(1..N)`, `InsertVertex`, `SetState_Vertex`); Label/Power (`Text`, `Location`, `Style:=ePowerGndPower`, `ShowNetName`, `Orientation`).
```pascal
SchServer.ProcessControl.PreProcess(Sch, '');
// modify: SchServer.RobotManager.SendMessage(Obj.I_ObjectAddress, c_BroadCast, SCHM_BeginModify/SCHM_EndModify, c_NoEventData)
// add: SchServer.SchObjectFactory(eWire, eCreate_Default) -> Sch.RegisterSchObjectInContainer(Obj)
//   + SchServer.RobotManager.SendMessage(Sch.I_ObjectAddress, c_BroadCast, SCHM_PrimitiveRegistration, Obj.I_ObjectAddress)
// delete: Sch.RemoveSchObject(Obj) + same SchServer.RobotManager.SendMessage(..., SCHM_PrimitiveRegistration, ...)
SchServer.ProcessControl.PostProcess(Sch, ''); Sch.GraphicallyInvalidate;
```
Background-safe. `LoadComponentFromLibrary(LibRef, LibPath)`: register → `MoveToXY` → set `SourceLibraryName` (else `*`) → set fresh 8-char `UniqueId` inside `SCHM_BeginModify`/`EndModify` (shared `UniqueId` merges parts; `Sch:ResetUniqueIds` raises a dialog). `.SchLib`: `Lib.SchLibIterator_Create`.

## Board objects
Units: `MMsToCoord`/`CoordToMMs`, `MilsToCoord`/`CoordToMils`; absolute coords relative to `Board.XOrigin, Board.YOrigin`.
- Iterators: `It := Board.BoardIterator_Create` (`AddFilter_ObjectSet`, `AddFilter_LayerSet(AllLayers)`, `AddFilter_Method(eProcessAll)`, `FirstPCBObject`/`NextPCBObject`, `Board.BoardIterator_Destroy(It)`); `SIt := Board.SpatialIterator_Create` (`AddFilter_Area(X1,Y1,X2,Y2)`, `Board.SpatialIterator_Destroy(SIt)`); `Board.GetPcbComponentByRefDes('R1')`.
- Kinds: `eComponentObject`, `eTrackObject`, `eArcObject`, `eViaObject`, `ePadObject`, `eFillObject`, `eRegionObject`, `ePolyObject`, `eTextObject`, `eNetObject`, `eRuleObject`, `eViolationObject`, `eComponentBodyObject`, `eConnectionObject`.
- Layers: `eTopLayer`, `eBottomLayer`, `eMidLayer1..`, `eTopOverlay`, `eBottomOverlay`, `eMechanical1..`; `Layer2String(L)`.
- Props: Component (`Name.Text`, `Comment.Text`, `Pattern`, `x`, `y`, `Rotation`, `Layer`, `MoveToXY`); Track (`X1 Y1 X2 Y2 Width Layer Net`); Via (`x y Size HoleSize LowLayer HighLayer Net`); Pad (`Name`, `Component`, `Net`, `x`, `y`); Any (`Descriptor`, `Net`, `InPolygon`, `BoundingRectangle`).
```pascal
// Board MUST be current (Client.ShowDocument(SD)) — PCBM_BoardRegisteration targets current board's undo!
PCBServer.PreProcess;
Obj := PCBServer.PCBObjectFactory(eTrackObject, eNoDimension, eCreate_Default);
Board.AddPCBObject(Obj);
PCBServer.SendMessageToRobots(Board.I_ObjectAddress, c_Broadcast, PCBM_BoardRegisteration, Obj.I_ObjectAddress);
// modify: PCBM_BeginModify/EndModify on Obj.I_ObjectAddress; delete: Board.RemovePCBObject(Obj) + PCBM_BoardRegisteration
PCBServer.PostProcess; Board.GraphicallyInvalidate;
```

## Rules, DRC & processes
- Rules (`eRuleObject`): `Name`, `RuleKind` (`eRule_Clearance`, `eRule_ShortCircuit`, `eRule_MaxMinWidth`, `eRule_MaxMinHoleSize`, `eRule_HoleToHoleClearance`), `Enabled`, `DRCEnabled`, `IsUnary`, `Descriptor`, `Scope1Includes(P)`, `CheckBinaryScope(P1,P2)`, `ActualCheck(P1,P2|nil)` → `IPCB_Violation` (`Descriptor`, `Rule`, `Primitive1`, `Primitive2`). Skip `InPolygon` pour regions (keep tracks).
- Processes (`ResetParameters; AddStringParameter(K,V); RunProcess('Server:Process');` — acts on the **focused** document unless its parameters name one; defs in `<Altium>\System\*.rcs`):
  - `WorkspaceManager:GenerateReport` `Action=Run|ObjectKind=OutputBatch|OutputMedium=<container>` — headless Gerber/drill/ODB (~3s; avoid `OpenOutput<N>=1`).
  - `WorkspaceManager:Print` `Action=PublishToPDF|ObjectKind=OutputBatch|OutputMedium=PDF|DisableDialog=True` — broken headlessly.
  - `WorkspaceManager:Compare` `ObjectKind=Project|Action=UpdateMe` (board front; sch: `Action=UpdateOther|Index=1`) — modal ECO (`pcb_update_from_sch.pas`).
  - `PCB:DesignRuleCheck` — modal DRC; writes `Project Outputs for <project>\Design Rule Check - <board>.html/.drc` + `eViolationObject` markers.

## Libraries
```pascal
// New doc/lib: OpenNewDocument -> DoSafeChangeFileNameAndSave; remove default Component_1 / PCBComponent_1
SD := Client.OpenNewDocument('SCHLIB', '', 'X.SchLib', False); SD.DoSafeChangeFileNameAndSave(Path, 'SCHLIB');
// Symbol: eSchComponent (CurrentPartID:=1; DisplayMode:=0; PartCount:=1; LibReference; Designator.Text; Comment.Text)
//   + ePin (Designator, Name, Electrical: eElectricInput/Output/IO/Passive/Power/OpenCollector/OpenEmitter/HiZ, PinLength, Location, Orientation, OwnerPartId, OwnerPartDisplayMode)
//   + Comp.AddSchImplementation (ModelName, ModelType:='PCBLIB', AddDataFileLink('FP','Lib.PcbLib','PCBLIB'), IsCurrent:=True)
//   -> Lib.AddSchComponent(Comp); SchServer.RobotManager.SendMessage(nil, c_BroadCast, SCHM_PrimitiveRegistration, Comp.I_ObjectAddress);
//   Lib.RemoveSchComponent(Old);
// Footprint: FP := PCBServer.CreatePCBLibComp; FP.Name := 'FP'; FP.Height := ...; Lib.RegisterComponent(FP);
//   FP.AddPCBObject(Pad) + PCBM_BoardRegisteration on FP.I_ObjectAddress
//   Lib.GetComponentByName('FP'); Lib.RemoveComponent(FP); Lib.CurrentComponent := FP;
//   Body := PCBObjectFactory(eComponentBodyObject,...); Body.SetOutlineContour(PCBContourFactory);
//   Body.Model := Body.ModelFactory_CreateExtruded(MinZ,MaxZ,Color) // or ModelFactory_FromFilename(Step,False) + SetState_FromModel
```
- Pin `Location` is on body; electrical tip is `Location + PinLength` along `Orientation` (0 R, 90 U, 180 L, 270 D).
- Footprint coords are local (0,0); active editor footprint sits at `Lib.Board.XOrigin` (50000 mil) → read `P.x - FP.x`, copy from `FP.x, FP.y`.
- `IntegratedLibraryManager`: `InstalledLibraryCount/Path(I)`, `AvailableLibraryCount/Path(I)`.
- IPC batch: `PCB:BatchPCBLibCreate` (PcbLib front, CSV per package, `recipes/ipc_batch_columns.txt`, auto-closes; avoid wizard `PCB:PCBLibCreate`).

## Board shape, nets, routing, polygons & `BpExpect` dialogs
- **Outline**: draw mechanical tracks, select only them, run `PCB:PlaceBoardOutline` `MODE=BOARDOUTLINE_FROM_SEL_PRIMS` (direct `Board.BoardOutline` edits do nothing).
- **Pad nets**: must call both `Pad.Net := Net` and `Net.AddPCBObject(Pad)` or net vanishes on reload.
- **Selection**: `Obj.Selected := True` (`Board.SelectecObjectCount`); `PCB:RunQuery` `Apply=True|Expr=...|Select=True|Mask=False|Zoom=False`; `PCB:DeSelect` `Scope=All`.
- **Situs**: `PCB:Autoroute` `Action=Start` (modal), `BetweenSelectedComponents`, `OnSelectedComponents` (no dialog). Avoid `Net`/`Connection`/`Component`/`Area` (interactive: wait for click) and `NetClass`/`ComponentClass` (chooser dialog). Selective nets: add priority-1 `eRule_RoutingLayers` (`Scope1Expression := 'Not (InNet(''A'') or InNet(''B''))'`, all `RoutingLayers[L]:=False`), route, delete rule. Unrouted = `eConnectionObject`.
- **ActiveRoute** (`ActiveRouteOptions:ActiveRouteCmd`/`PCB:AutorouteEx`): needs mouse selection + panel `.scmd`.
- **Polygon**: `ePolyObject` (`Layer`, `Net`, `PolyHatchStyle:=ePolySolid`, `PourOver`, `RemoveDead`, `PointCount:=N`, `Segments[0..N]:=Seg` where `Seg:=TPolySegment; Seg.Kind:=ePolySegmentLine; Seg.vx/vy`, last closing on first) → add → `Poly.Rebuild` (repour inside `PCBM_BeginModify`/`EndModify`).
- **`BpExpect` dialogs**:
  - ECO: `"Component Links"` (if unlinked) → `"Engineering Change Order"` (`Validate Changes`, `Execute Changes`, `Close`); single-button `"Information"` auto-clicked; `pcb_update_from_sch.pas` fails unsaved if diffs remain.
  - Situs: `"Situs Routing Strategies"` (`Route All`).
  - IPC batch: `"IPC... Footprints Batch generator"` (`Add Files` → `"Open"`: `text 1 = <path>`, `click Open`).
  - WPF (`HwndWrapper[...]`): unreadable controls; hub leaves unexpected ones for person (`dialogs`).
