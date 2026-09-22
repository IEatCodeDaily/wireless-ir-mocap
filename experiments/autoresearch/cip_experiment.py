"""Callback-based phase orchestration. Importing performs no I/O."""
import re
from cip_register_audit import fields, expected_manual, verify

def validate_ack(text,command,state):
    if not isinstance(text,str) or re.search(r'\b(?:FAILED|ERROR|Error)\b',text):raise ValueError('CIP response not text or reports failure')
    lines=re.findall(r'^cip ([^\r\n]+)[\r]*$',text,re.M)
    if len(lines)!=1:raise ValueError('Require exactly one CIP state ACK')
    tokens=lines[0].split();pairs=[token.split('=',1) for token in tokens]
    if any(len(p)!=2 for p in pairs):raise ValueError('Malformed CIP state ACK')
    f=dict(pairs)
    if len(f)!=len(pairs):raise ValueError('Duplicate CIP ACK field')
    if command in ('cam cip match','cam cip edgeplus1','cam cip edgereturn'):
        required_state={'cam cip match':'matched','cam cip edgeplus1':'edgeplus1','cam cip edgereturn':'edgereturn'}[command]
        if set(f)!={'state','generation','restore_pending','edge','denoise','sharpen'} or f['state']!=required_state or f['restore_pending']!='1':raise ValueError('CIP transition not acknowledged')
        for k in ['edge','denoise','sharpen']:
            if not re.fullmatch('[0-9]+',f[k]) or int(f[k])>255:raise ValueError('Invalid CIP threshold')
        if command!='cam cip match':
            required=(25,22,6) if command=='cam cip edgeplus1' else (24,22,6)
            if tuple(int(f[k]) for k in ('edge','denoise','sharpen'))!=required:raise ValueError('Unexpected fixed CIP candidate fields')
    elif command=='cam cip restore':
        if set(f)!={'state','generation','restore_pending'} or f['state']!='restored' or f['restore_pending']!='0':raise ValueError('CIP restoration not established')
    else:raise ValueError('Unexpected CIP command')
    if not re.fullmatch('[0-9]+',f['generation']) or not 0<int(f['generation'])<2**64:raise ValueError('Invalid CIP generation')
    generation=int(f['generation'])
    if command=='cam cip match':state['matched_generation']=generation
    elif state.get('matched_generation')!=generation:
        state['unbound_restore_ack' if command=='cam cip restore' else 'unbound_transition_ack']={'command':command,**f}
        raise ValueError('CIP transition generation absent from match ACK or mismatched')
    state.setdefault('acknowledgments',[]).append(f)
    return f

def audit_snapshot(sensor_registers,phase,expected,state,report):
    entry={'phase':phase,'expected':dict(expected),'passed':False}
    report.setdefault('cip_register_audits',[]).append(entry)
    try:
        snapshot=sensor_registers(phase)
        entry['snapshot']=snapshot
        entry['actual']=verify(snapshot,expected)
        entry['passed']=True
        return snapshot
    except BaseException as error:
        state['restore_needed']=True
        entry['error']=type(error).__name__+': '+str(error)
        raise

def restore(cmd, ack, state, report, label, sensor_registers):
    if not state['restore_needed']:
        return
    entry={'phase':label,'attempted':True}
    report.setdefault('cip_restore_attempts',[]).append(entry)
    try:
        response=cmd('cam cip restore')
        ack(response,'cam cip restore')
        entry['machine_ack_verified']=True
        audit_snapshot(sensor_registers,label+'-readback',state['original_fields'],state,report)
        entry['registers_verified']=True
        entry['acknowledged']=True
        state['restore_needed']=False
    except BaseException as error:
        entry.update(acknowledged=False,error=type(error).__name__+': '+str(error))
        raise

def run(cmd, ack, sensor_registers, frame, compare, baseline, reference,
        frames, state, report, edge_experiment=False):
    if baseline is None or frames<20:
        raise ValueError('CIP experiment requires a complete baseline')
    baseline_rows=[r for r in report['frames'] if r['phase']=='sample']
    if len(baseline_rows)!=frames or any(not r['stationarity']['matches_reference'] for r in baseline_rows):
        raise ValueError('CIP experiment refused: baseline not stationary')
    report['cip_experiment']={'same_session_required':True,'original_reference_retained':True,
                              'baseline_sha256':__import__('hashlib').sha256(baseline).hexdigest(),
                              'phases':[],'interpretation':'Matched-current control only; no parameter perturbation or reference promotion.'}
    report['cip_experiment']['edge_experiment']=edge_experiment
    if edge_experiment:report['cip_experiment']['interpretation']='One predeclared edge24-to25-to24 candidate; candidate differences are observations, not integrity acceptance or reference promotion.'
    def collect(name,expected,candidate=False):
        phase={'name':name,'matches_baseline':True,'samples':0,'candidate_observation':candidate,'integrity_qualified':False}
        report['cip_experiment']['phases'].append(phase)
        audit_snapshot(sensor_registers,name+'-before-drain',expected,state,report)
        for i in range(12):frame(name+'-drain',i)
        audit_snapshot(sensor_registers,name+'-after-drain',expected,state,report)
        for i in range(frames):
            payload,row=frame(name+'-sample',i)
            row['baseline_comparison']=compare(payload,baseline)
            if reference is not None:
                row['reference_comparison']=compare(payload,reference)
                if not row['reference_comparison']['matches_reference']:
                    report['validation_errors'].append(f'{name} frame {i}: explicit reference mismatch')
            phase['samples']+=1
            if candidate:report.setdefault('cip_candidate_outcomes',[]).append({'phase':name,'index':i,'baseline_comparison':row['baseline_comparison'],'integrity_accepted':False})
            if not row['baseline_comparison']['matches_reference']:
                phase['matches_baseline']=False
                if not candidate:report['validation_errors'].append(f'{name} frame {i}: baseline pixel mismatch')
        audit_snapshot(sensor_registers,name+'-after-samples',expected,state,report)
        return phase['matches_baseline']
    before=sensor_registers('cip-before-match')
    state['original_fields']=fields(before)
    if state['original_fields']['0x5308']&0x50:raise ValueError('CIP baseline already manual')
    # A lost response cannot establish that the device did not change registers.
    state['restore_needed']=True
    acknowledgment=ack(cmd('cam cip match'),'cam cip match')
    manual=expected_manual(before,acknowledgment)
    report['cip_experiment']['expected_manual']=manual
    report['cip_experiment']['original_fields']=state['original_fields']
    if edge_experiment and tuple(int(acknowledgment[k]) for k in ('edge','denoise','sharpen'))!=(24,22,6):raise ValueError('Predeclared edge experiment requires matched24/22/6')
    matched_ok=collect('cip-matched',manual)
    if edge_experiment:
        if not matched_ok:raise ValueError('Manual control failed; candidate not attempted')
        state['restore_needed']=True
        ack(cmd('cam cip edgeplus1'),'cam cip edgeplus1')
        candidate=dict(manual);candidate['0x5302']=25
        collect('cip-edge-plus-one',candidate,True)
        state['restore_needed']=True
        ack(cmd('cam cip edgereturn'),'cam cip edgereturn')
        if not collect('cip-manual-return',manual):raise ValueError('Manual return differs from baseline; candidate series stopped')
    restore(cmd,ack,state,report,'normal-before-restored-capture',sensor_registers)
    restored_ok=collect('cip-restored',state['original_fields'])
    if edge_experiment and not restored_ok:raise ValueError('Original restore differs from baseline')
