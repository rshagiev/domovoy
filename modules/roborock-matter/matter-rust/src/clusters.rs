use rs_matter::{
    dm::{
        ArrayAttributeRead, Cluster, HandlerContext, InvokeContext, ReadContext, WriteContext,
        clusters::decl::{
            globals::{
                ErrorStateStructBuilder, ModeOptionStructArrayBuilder, ModeOptionStructBuilder,
                OperationalStateStructArrayBuilder, OperationalStateStructBuilder,
            },
            identify, power_source as power, rvc_clean_mode as clean, rvc_operational_state as op,
            rvc_run_mode as run, service_area as area,
        },
    },
    error::{Error, ErrorCode},
    tlv::{
        Nullable, NullableBuilder, TLVBuilderParent, ToTLVArrayBuilder, ToTLVBuilder, Utf8Str,
        Utf8StrArrayBuilder, Utf8StrBuilder,
    },
    with,
};

use crate::robot::{CLEAN_MODES, EP, Robot, Room};

pub const RUN: Cluster<'static> = run::FULL_CLUSTER.with_revision(4);
pub const CLEAN: Cluster<'static> = clean::FULL_CLUSTER.with_revision(5);
pub const OPERATION: Cluster<'static> = op::FULL_CLUSTER
    .with_revision(3)
    .with_attrs(with!(required))
    .with_events(with!(op::EventId::OperationCompletion));
pub const ROOMS: Cluster<'static> = area::FULL_CLUSTER
    .with_revision(2)
    .with_features(area::Feature::MAPS.bits())
    .with_attrs(with!(required; area::AttributeId::SupportedMaps | area::AttributeId::CurrentArea))
    .with_cmds(with!(area::CommandId::SelectAreas));
pub const BATTERY: Cluster<'static> = power::FULL_CLUSTER
    .with_revision(3)
    .with_features(power::Feature::BATTERY.bits())
    .with_attrs(with!(system;
        power::AttributeId::Status |
        power::AttributeId::Order |
        power::AttributeId::Description |
        power::AttributeId::BatPercentRemaining |
        power::AttributeId::BatChargeLevel |
        power::AttributeId::BatReplaceability |
        power::AttributeId::EndpointList
    ))
    .with_events(with!());
pub const IDENTIFY: Cluster<'static> = identify::FULL_CLUSTER;

fn read_array<I, P, A, E>(
    read: ArrayAttributeRead<A, E>,
    entries: &[I],
    push: impl Fn(A, &I) -> Result<A, Error>,
    set: impl Fn(E, &I) -> Result<P, Error>,
    end: impl Fn(A) -> Result<P, Error>,
) -> Result<P, Error> {
    match read {
        ArrayAttributeRead::ReadAll(mut out) => {
            for entry in entries {
                out = push(out, entry)?;
            }
            end(out)
        }
        ArrayAttributeRead::ReadOne(index, out) => set(
            out,
            entries
                .get(index as usize)
                .ok_or(ErrorCode::ConstraintError)?,
        ),
        ArrayAttributeRead::ReadNone(out) => end(out),
    }
}

fn mode<P: TLVBuilderParent>(
    out: ModeOptionStructBuilder<P>,
    id: u8,
    label: &str,
    tags: &[u16],
) -> Result<P, Error> {
    let mut out = out.label(label.into())?.mode(id)?.mode_tags()?;
    for tag in tags {
        out = out.push()?.mfg_code(None)?.value(*tag)?.end()?;
    }
    out.end()?.end()
}

impl run::ClusterAsyncHandler for Robot {
    const CLUSTER: Cluster<'static> = RUN;

    fn dataver(&self) -> u32 {
        self.run_version.get()
    }
    fn dataver_changed(&self) {
        self.run_version.changed();
    }

    async fn supported_modes<P: TLVBuilderParent>(
        &self,
        _ctx: impl ReadContext,
        out: ArrayAttributeRead<ModeOptionStructArrayBuilder<P>, ModeOptionStructBuilder<P>>,
    ) -> Result<P, Error> {
        let modes = [(0, "Idle", [16384]), (1, "Cleaning", [16385])];
        read_array(
            out,
            &modes,
            |list, (id, label, tags)| mode(list.push()?, *id, label, tags),
            |entry, (id, label, tags)| mode(entry, *id, label, tags),
            ModeOptionStructArrayBuilder::end,
        )
    }

    async fn current_mode(&self, _ctx: impl ReadContext) -> Result<u8, Error> {
        Ok(self.reading().run())
    }

    async fn handle_change_to_mode<P: TLVBuilderParent>(
        &self,
        ctx: impl InvokeContext,
        req: run::ChangeToModeRequest<'_>,
        out: run::ChangeToModeResponseBuilder<P>,
    ) -> Result<P, Error> {
        let action = match req.new_mode()? {
            0 => "stop",
            1 => "start",
            _ => return out.status(1)?.status_text(None)?.end(),
        };
        let (status, text) = if self.command(&ctx, action).await.is_ok() {
            (0, None)
        } else {
            (2, Some("Roborock unavailable".into()))
        };
        out.status(status)?.status_text(text)?.end()
    }
}

fn clean_mode<P: TLVBuilderParent>(out: ModeOptionStructBuilder<P>, id: u8) -> Result<P, Error> {
    let profile = &CLEAN_MODES[usize::from(id)];
    if profile.water > 200 {
        mode(out, id, profile.label, &[16385, 16386, profile.tag])
    } else {
        mode(out, id, profile.label, &[16385, profile.tag])
    }
}

impl clean::ClusterAsyncHandler for Robot {
    const CLUSTER: Cluster<'static> = CLEAN;

    fn dataver(&self) -> u32 {
        self.clean_version.get()
    }
    fn dataver_changed(&self) {
        self.clean_version.changed();
    }

    async fn supported_modes<P: TLVBuilderParent>(
        &self,
        _ctx: impl ReadContext,
        out: ArrayAttributeRead<ModeOptionStructArrayBuilder<P>, ModeOptionStructBuilder<P>>,
    ) -> Result<P, Error> {
        read_array(
            out,
            &[0, 1, 2, 3, 4, 5],
            |list, id| clean_mode(list.push()?, *id),
            |entry, id| clean_mode(entry, *id),
            ModeOptionStructArrayBuilder::end,
        )
    }

    async fn current_mode(&self, _ctx: impl ReadContext) -> Result<u8, Error> {
        Ok(self.reading().clean)
    }

    async fn handle_change_to_mode<P: TLVBuilderParent>(
        &self,
        ctx: impl InvokeContext,
        req: clean::ChangeToModeRequest<'_>,
        out: clean::ChangeToModeResponseBuilder<P>,
    ) -> Result<P, Error> {
        let (status, text) = self.change_clean(&ctx, req.new_mode()?).await;
        out.status(status)?
            .status_text(text.map(Utf8Str::from))?
            .end()
    }
}

impl op::ClusterAsyncHandler for Robot {
    const CLUSTER: Cluster<'static> = OPERATION;

    fn dataver(&self) -> u32 {
        self.op_version.get()
    }
    fn dataver_changed(&self) {
        self.op_version.changed();
    }

    async fn run(&self, ctx: impl HandlerContext) -> Result<(), Error> {
        self.poll(ctx).await
    }

    async fn phase_list<P: TLVBuilderParent>(
        &self,
        _ctx: impl ReadContext,
        out: ArrayAttributeRead<NullableBuilder<P, Utf8StrArrayBuilder<P>>, Utf8StrBuilder<P>>,
    ) -> Result<P, Error> {
        match out {
            ArrayAttributeRead::ReadAll(out) | ArrayAttributeRead::ReadNone(out) => Ok(out.null()?),
            ArrayAttributeRead::ReadOne(..) => Err(ErrorCode::ConstraintError.into()),
        }
    }

    async fn current_phase(&self, _ctx: impl ReadContext) -> Result<Nullable<u8>, Error> {
        Ok(Nullable::none())
    }

    async fn operational_state_list<P: TLVBuilderParent>(
        &self,
        _ctx: impl ReadContext,
        out: ArrayAttributeRead<
            OperationalStateStructArrayBuilder<P>,
            OperationalStateStructBuilder<P>,
        >,
    ) -> Result<P, Error> {
        read_array(
            out,
            &[0, 1, 2, 3, 64, 65, 66],
            |list, id| {
                list.push()?
                    .operational_state_id(*id)?
                    .operational_state_label(None)?
                    .end()
            },
            |entry, id| {
                entry
                    .operational_state_id(*id)?
                    .operational_state_label(None)?
                    .end()
            },
            OperationalStateStructArrayBuilder::end,
        )
    }

    async fn operational_state(&self, _ctx: impl ReadContext) -> Result<u8, Error> {
        self.note_controller_read();
        Ok(self.reading().operation as u8)
    }

    async fn operational_error<P: TLVBuilderParent>(
        &self,
        _ctx: impl ReadContext,
        out: ErrorStateStructBuilder<P>,
    ) -> Result<P, Error> {
        op_error(out, self.reading().error)
    }

    async fn handle_pause<P: TLVBuilderParent>(
        &self,
        ctx: impl InvokeContext,
        out: op::OperationalCommandResponseBuilder<P>,
    ) -> Result<P, Error> {
        operate(self, ctx, out, "pause").await
    }

    async fn handle_resume<P: TLVBuilderParent>(
        &self,
        ctx: impl InvokeContext,
        out: op::OperationalCommandResponseBuilder<P>,
    ) -> Result<P, Error> {
        operate(self, ctx, out, "resume").await
    }

    async fn handle_go_home<P: TLVBuilderParent>(
        &self,
        ctx: impl InvokeContext,
        out: op::OperationalCommandResponseBuilder<P>,
    ) -> Result<P, Error> {
        operate(self, ctx, out, "dock").await
    }
}

fn op_error<P: TLVBuilderParent>(out: ErrorStateStructBuilder<P>, code: u8) -> Result<P, Error> {
    out.error_state_id(code)?
        .error_state_label(None)?
        .error_state_details(None)?
        .end()
}

async fn operate<P: TLVBuilderParent>(
    robot: &Robot,
    ctx: impl InvokeContext,
    out: op::OperationalCommandResponseBuilder<P>,
    action: &str,
) -> Result<P, Error> {
    let code = if robot.command(&ctx, action).await.is_ok() {
        0
    } else {
        2
    };
    op_error(out.command_response_state()?, code)?.end()
}

fn room<P: TLVBuilderParent>(
    out: area::AreaStructBuilder<P>,
    map: u32,
    room: &Room,
) -> Result<P, Error> {
    out.area_id(room.id)?
        .map_id(Nullable::some(map))?
        .area_info()?
        .location_info()?
        .non_null()?
        .location_name(room.name.as_str().into())?
        .floor_number(Nullable::none())?
        .area_type(Nullable::none())?
        .end()?
        .landmark_info()?
        .null()?
        .end()?
        .end()
}

impl area::ClusterAsyncHandler for Robot {
    const CLUSTER: Cluster<'static> = ROOMS;

    fn dataver(&self) -> u32 {
        self.room_version.get()
    }
    fn dataver_changed(&self) {
        self.room_version.changed();
    }

    async fn supported_areas<P: TLVBuilderParent>(
        &self,
        _ctx: impl ReadContext,
        out: ArrayAttributeRead<area::AreaStructArrayBuilder<P>, area::AreaStructBuilder<P>>,
    ) -> Result<P, Error> {
        let id = u32::from(self.catalog.map);
        read_array(
            out,
            &self.catalog.rooms,
            |list, item| room(list.push()?, id, item),
            |entry, item| room(entry, id, item),
            area::AreaStructArrayBuilder::end,
        )
    }

    async fn supported_maps<P: TLVBuilderParent>(
        &self,
        _ctx: impl ReadContext,
        out: ArrayAttributeRead<area::MapStructArrayBuilder<P>, area::MapStructBuilder<P>>,
    ) -> Result<P, Error> {
        let entry = (u32::from(self.catalog.map), self.catalog.name.as_str());
        read_array(
            out,
            &[entry],
            |list, (id, name)| list.push()?.map_id(*id)?.name((*name).into())?.end(),
            |item, (id, name)| item.map_id(*id)?.name((*name).into())?.end(),
            area::MapStructArrayBuilder::end,
        )
    }

    async fn selected_areas<P: TLVBuilderParent>(
        &self,
        _ctx: impl ReadContext,
        out: ArrayAttributeRead<ToTLVArrayBuilder<P, u32>, ToTLVBuilder<P, u32>>,
    ) -> Result<P, Error> {
        read_array(
            out,
            &self.selected(),
            |list, id| Ok(list.push(id)?),
            |item, id| Ok(item.set(id)?),
            |list| Ok(list.end()?),
        )
    }

    async fn current_area(&self, _ctx: impl ReadContext) -> Result<Nullable<u32>, Error> {
        Ok(Nullable::none())
    }

    async fn handle_select_areas<P: TLVBuilderParent>(
        &self,
        ctx: impl InvokeContext,
        req: area::SelectAreasRequest<'_>,
        out: area::SelectAreasResponseBuilder<P>,
    ) -> Result<P, Error> {
        let mut selected = Vec::with_capacity(self.catalog.rooms.len());
        for id in req.new_areas()?.iter() {
            if selected.len() == self.catalog.rooms.len() {
                return out
                    .status(area::SelectAreasStatus::InvalidSet)?
                    .status_text("Too many rooms".into())?
                    .end();
            }
            selected.push(id?);
        }
        let (status, text) = self.select_rooms(&ctx, selected).await;
        let status = match status {
            0 => area::SelectAreasStatus::Success,
            1 => area::SelectAreasStatus::UnsupportedArea,
            2 => area::SelectAreasStatus::InvalidInMode,
            _ => area::SelectAreasStatus::InvalidSet,
        };
        out.status(status)?
            .status_text(text.unwrap_or_default().into())?
            .end()
    }

    async fn handle_skip_area<P: TLVBuilderParent>(
        &self,
        _ctx: impl InvokeContext,
        _req: area::SkipAreaRequest<'_>,
        _out: area::SkipAreaResponseBuilder<P>,
    ) -> Result<P, Error> {
        Err(ErrorCode::NotFound.into())
    }
}

impl power::ClusterHandler for Robot {
    const CLUSTER: Cluster<'static> = BATTERY;

    fn dataver(&self) -> u32 {
        self.battery_version.get()
    }
    fn dataver_changed(&self) {
        self.battery_version.changed();
    }

    fn status(&self, _ctx: impl ReadContext) -> Result<power::PowerSourceStatusEnum, Error> {
        Ok(power::PowerSourceStatusEnum::Active)
    }

    fn order(&self, _ctx: impl ReadContext) -> Result<u8, Error> {
        Ok(0)
    }

    fn description<P: TLVBuilderParent>(
        &self,
        _ctx: impl ReadContext,
        out: Utf8StrBuilder<P>,
    ) -> Result<P, Error> {
        Ok(out.set("Battery")?)
    }

    fn bat_percent_remaining(&self, _ctx: impl ReadContext) -> Result<Nullable<u8>, Error> {
        Ok(Nullable::some(self.reading().battery))
    }

    fn bat_charge_level(&self, _ctx: impl ReadContext) -> Result<power::BatChargeLevelEnum, Error> {
        Ok(match self.reading().battery {
            0..20 => power::BatChargeLevelEnum::Critical,
            20..40 => power::BatChargeLevelEnum::Warning,
            _ => power::BatChargeLevelEnum::OK,
        })
    }

    fn bat_replaceability(
        &self,
        _ctx: impl ReadContext,
    ) -> Result<power::BatReplaceabilityEnum, Error> {
        Ok(power::BatReplaceabilityEnum::NotReplaceable)
    }

    fn endpoint_list<P: TLVBuilderParent>(
        &self,
        _ctx: impl ReadContext,
        out: ArrayAttributeRead<ToTLVArrayBuilder<P, u16>, ToTLVBuilder<P, u16>>,
    ) -> Result<P, Error> {
        read_array(
            out,
            &[EP],
            |list, id| Ok(list.push(id)?),
            |item, id| Ok(item.set(id)?),
            |list| Ok(list.end()?),
        )
    }
}

pub struct Identify<'a> {
    pub robot: &'a Robot,
    pub version: rs_matter::dm::Dataver,
}

impl identify::ClusterAsyncHandler for Identify<'_> {
    const CLUSTER: Cluster<'static> = IDENTIFY;

    fn dataver(&self) -> u32 {
        self.version.get()
    }
    fn dataver_changed(&self) {
        self.version.changed();
    }

    async fn identify_time(&self, _ctx: impl ReadContext) -> Result<u16, Error> {
        Ok(0)
    }

    async fn identify_type(
        &self,
        _ctx: impl ReadContext,
    ) -> Result<identify::IdentifyTypeEnum, Error> {
        Ok(identify::IdentifyTypeEnum::AudibleBeep)
    }

    async fn set_identify_time(&self, ctx: impl WriteContext, seconds: u16) -> Result<(), Error> {
        if seconds > 0 {
            self.robot
                .command(&ctx, "locate")
                .await
                .map_err(|_| ErrorCode::Failure)?;
        }
        Ok(())
    }

    async fn handle_identify(
        &self,
        ctx: impl InvokeContext,
        req: identify::IdentifyRequest<'_>,
    ) -> Result<(), Error> {
        if req.identify_time()? > 0 {
            self.robot
                .command(&ctx, "locate")
                .await
                .map_err(|_| ErrorCode::Failure)?;
        }
        Ok(())
    }

    async fn handle_trigger_effect(
        &self,
        _ctx: impl InvokeContext,
        _req: identify::TriggerEffectRequest<'_>,
    ) -> Result<(), Error> {
        Ok(())
    }
}
